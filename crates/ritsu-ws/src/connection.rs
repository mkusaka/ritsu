use crate::{
    frame::Role,
    handshake::{hidden, ClientRequest, RequestReader, ServerOptions},
    session::{
        attempt, attempt_deferred, receive, waits, Chunk, Config, Inbound, Input, Link, Outbound,
        Stop, Waited,
    },
    split::{self, Receiver, Sender},
    CloseFrame, Error, Message, Payload,
};
use ritsu::{
    coop::unconstrained,
    io::{append_some, AsyncRead, AsyncWrite, OwnedReadHalf, OwnedWriteHalf, TcpStream, Transfer},
    time::{self, timeout_at},
};
use std::{
    fmt,
    future::{poll_fn, Future},
    io,
    pin::pin,
    task::{Context, Poll},
    time::{Duration, Instant},
};

/// How long a blocked send stays with one direction.
const SLICE: Duration = Duration::from_millis(20);
/// Longest pause between looks for input while a send stays blocked.
const MAX_SLICE: Duration = Duration::from_millis(320);

/// A WebSocket connection over the byte stream `S`.
///
/// # Progress
///
/// Keep calling [`recv`](Self::recv) to process control frames and run
/// keepalive. A blocked send can also process control frames during read-ahead.
///
/// [`send`](Self::send) waits until the peer has room. A peer that is itself
/// blocked in a send makes none until someone reads its message. A blocked send
/// therefore also receives, and stores messages for the next `recv` within
/// [`Config::read_ahead`]. This lets two peers with room for read-ahead
/// each send one message at the same time, subject to limits and timeouts.
///
/// **Limit:** once the stored messages reach that bound, a send only waits for
/// the peer. Two peers that both keep sending without calling `recv` can
/// block each other until a timeout. No bounded buffer can prevent that. Call `recv` between
/// sends, use [`into_split`](Self::into_split) to do both at once, or set
/// [`Config::send_timeout`] to turn the standstill into an error.
///
/// While open, `recv` does not wait for the peer to read. If a reply cannot be
/// written, it waits for input and tries again after 1 to 20 milliseconds.
///
/// Both need a stream whose read works while its output is blocked, and whose
/// operations go on when they are dropped and repeated. Sockets do.
///
/// # Cancellation
///
/// Every method may be dropped at any await point and called again. Received
/// bytes and unsent frames are kept in this value. No frame is lost, repeated
/// or torn. This requires that a pending read or write of the stream has no
/// effect when dropped, which holds for `ritsu::io` sockets.
///
/// # Closing
///
/// Before [`recv`](Self::recv) reports the end of the connection for any reason,
/// it attempts to close the stream for writing. If that fails or times out,
/// a TLS peer can see truncation. Drop the connection, which a
/// server should do at once. A client's last `recv` or `close` waits for that, see
/// [`Config::server_close_timeout`]. Dropping the connection earlier cuts it off.
///
/// After a protocol error, dropping a socket with unread input can discard the
/// close frame before the peer reads it. Take the stream with
/// [`into_inner`](Self::into_inner) and call `close_gracefully` to avoid that.
pub struct WebSocket<S> {
    link: Whole<S>,
    inbound: Inbound,
    protocol: Option<String>,
}

struct Whole<S> {
    stream: S,
    chunk: Chunk,
    out: Outbound,
    /// A receive found output blocked. When it tries again, and the pause
    /// before that.
    retry: Option<(Instant, Duration)>,
    turn: Option<Turn>,
}

/// What a blocked send waits for. The stream allows one operation at a time. The
/// state is kept here so that a send that is dropped and repeated still
/// alternates.
#[derive(Clone, Copy)]
enum Turn {
    /// Wait for the write. After a pause without success look for input.
    Output { end: Instant, pause: Duration },
    /// The peer is sending. Wait for its input and try the write in between.
    Input { end: Instant },
}

impl<S> fmt::Debug for WebSocket<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSocket")
            .field("protocol", &hidden(self.protocol.as_slice()))
            .field("peer_close", &self.link.out.peer_close)
            .finish_non_exhaustive()
    }
}

/// Read one upgrade request from a new stream, answer it and return the
/// connection. A refused request is answered before this returns
/// [`Error::Rejected`]. A malformed one is answered with status 400.
///
/// [`Config::handshake_timeout`] limits the whole exchange. A timeout, an error
/// or dropping the future drops the stream.
pub async fn accept<S: AsyncRead + AsyncWrite>(
    stream: S,
    options: &ServerOptions,
    config: Config,
) -> Result<WebSocket<S>, Error> {
    config.check()?;
    let end = deadline(&config);
    // Boxed, so that a server's connection futures stay small.
    timeout_at(end, Box::pin(open_server(stream, options, config)))
        .await
        .unwrap_or(Err(Error::HandshakeTimeout))
}

async fn open_server<S: AsyncRead + AsyncWrite>(
    mut stream: S,
    options: &ServerOptions,
    config: Config,
) -> Result<WebSocket<S>, Error> {
    let mut reader = RequestReader::new();
    let (head, rest) = loop {
        let mut input = receive_some(&mut stream).await?;
        match reader.feed(&input) {
            Ok(None) => {}
            Ok(Some((used, head))) => break (head, input.split_off(used)),
            Err(error) => {
                let answer: &[u8] =
                    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                send(&mut stream, answer).await?;
                return Err(Error::Request(error));
            }
        }
    };
    match options.respond(&head.as_request()) {
        Ok(upgrade) => {
            send(&mut stream, &upgrade.to_bytes()).await?;
            let socket = WebSocket::new(stream, Role::Server, config, rest)?;
            Ok(socket.with_protocol(upgrade.protocol))
        }
        Err(rejection) => {
            send(&mut stream, &rejection.to_bytes()).await?;
            Err(Error::Rejected(rejection))
        }
    }
}

/// Send an upgrade request over a new stream and check the response.
///
/// [`Config::handshake_timeout`] limits the whole exchange. A timeout, an error
/// or dropping the future drops the stream.
pub async fn connect<S: AsyncRead + AsyncWrite>(
    stream: S,
    request: &ClientRequest,
    config: Config,
) -> Result<WebSocket<S>, Error> {
    config.check()?;
    let end = deadline(&config);
    timeout_at(end, Box::pin(open_client(stream, request, config)))
        .await
        .unwrap_or(Err(Error::HandshakeTimeout))
}

async fn open_client<S: AsyncRead + AsyncWrite>(
    mut stream: S,
    request: &ClientRequest,
    config: Config,
) -> Result<WebSocket<S>, Error> {
    let mut handshake = request.start()?;
    send(&mut stream, handshake.request()).await?;
    loop {
        let mut input = receive_some(&mut stream).await?;
        if let Some((used, protocol)) = handshake.feed(&input)? {
            let rest = input.split_off(used);
            let socket = WebSocket::new(stream, Role::Client, config, rest)?;
            return Ok(socket.with_protocol(protocol));
        }
    }
}

fn deadline(config: &Config) -> Option<Instant> {
    time::now().checked_add(config.handshake_timeout?)
}

async fn send<S: AsyncWrite>(stream: &mut S, head: &[u8]) -> io::Result<()> {
    Transfer::new(head).write_all(stream).await?;
    stream.flush().await
}

async fn receive_some<S: AsyncRead>(stream: &mut S) -> Result<Vec<u8>, Error> {
    let mut input = Vec::new();
    match append_some(stream, &mut input, 4096).await? {
        0 => Err(Error::Eof),
        _ => Ok(input),
    }
}

impl<S: AsyncRead + AsyncWrite> WebSocket<S> {
    /// Use a stream after its handshake. `buffered` holds bytes that were read
    /// beyond the request or response head. They are the first frames.
    /// Fails with [`Error::Config`] if a value of the configuration is unusable.
    pub fn new(stream: S, role: Role, config: Config, buffered: Vec<u8>) -> Result<Self, Error> {
        config.check()?;
        let out = Outbound::new(role, &config);
        let inbound = Inbound::new(role, &config, buffered);
        Ok(Self::assemble(stream, Chunk::empty(), out, inbound, None))
    }

    /// Receive the next message. `None` means that both sides have closed. A
    /// close by the peer is answered first.
    ///
    /// Dropping the future loses no message. The next call continues.
    pub async fn recv(&mut self) -> Result<Option<Message>, Error> {
        receive(&mut self.link, &mut self.inbound).await
    }

    /// Send one message: [`ready`](Self::ready), [`queue`](Self::queue) and
    /// [`flush`](Self::flush).
    ///
    /// If the future is dropped, the message is either not accepted or queued
    /// as a whole. A queued message is sent by the next `recv`, `send` or
    /// `flush`, so do not send it again. [`accepted`](Self::accepted) tells the
    /// two apart. Call the three steps yourself to avoid the question.
    pub async fn send(&mut self, message: impl Into<Payload<'_>>) -> Result<(), Error> {
        let payload = message.into();
        if self.link.out.has_room()? {
            self.link.out.queue_checked(payload)?;
        } else {
            self.flush().await?;
            // Read-ahead can close the connection while this flush waits.
            self.queue(payload)?;
        }
        self.flush().await
    }

    /// Wait until less than [`Config::write_buffer`] bytes are unsent. Dropping
    /// the future has no effect on queued messages.
    pub async fn ready(&mut self) -> Result<(), Error> {
        if !self.link.out.has_room()? {
            self.flush().await?;
        }
        Ok(())
    }

    /// Accept a message without sending it. It is accepted as a whole or, on an
    /// error, not at all. Call [`ready`](Self::ready) first to bound memory.
    pub fn queue<'a>(&mut self, message: impl Into<Payload<'a>>) -> Result<(), Error> {
        self.link.out.queue(message.into())
    }

    /// Hand all queued frames to the stream and flush it. If it is blocked, received messages
    /// are stored as described for [`WebSocket`]. Dropping the future keeps the
    /// rest queued.
    ///
    /// This covers the frames queued at the call. Answers to pings that arrive
    /// meanwhile may stay queued for the next `recv`, `send` or `flush`, so a
    /// peer that keeps pinging cannot keep this call from returning.
    ///
    /// An error means that at least one accepted message was not handed over
    /// completely. If the connection ended after the last one was, this succeeds.
    pub async fn flush(&mut self) -> Result<(), Error> {
        let mut probed = false;
        let start = self.link.out.flushes;
        while self.link.load_owed(start)? {
            ritsu::coop::checkpoint().await;
            let fresh = self.link.turn.is_none()
                && !self.link.out.is_closing()
                && !self.inbound.unfinished();
            let (end, pause) = if fresh {
                if self.link.chunk.flush_pending()
                    && poll_fn(|cx| Poll::Ready(self.link.poll_flush(cx))).await?
                {
                    if !self.link.out.pending() {
                        break;
                    }
                    continue;
                }
                (None, SLICE)
            } else {
                let now = time::now();
                let deadline = self.link.out.output_deadline();
                if deadline.is_some_and(|end| end <= now) {
                    if probed {
                        self.link.out.halt(Stop::CloseTimeout);
                        continue;
                    }
                    probed = true;
                    // The last chance goes to the output, not to a turn of the input.
                    self.link.turn = None;
                    ritsu::coop::yield_now().await;
                }
                let first = Turn::Output {
                    end: now + SLICE,
                    pause: SLICE,
                };
                match *self.link.turn.get_or_insert(first) {
                    Turn::Output { end, pause } => {
                        (Some(deadline.map_or(end, |due| due.min(end))), pause)
                    }
                    Turn::Input { end } => {
                        // The deadline has passed, so this is a single attempt.
                        let step = poll_fn(|cx| Poll::Ready(pin!(self.link.step()).poll(cx))).await;
                        if let Poll::Ready(result) = step {
                            result?;
                            if !self.link.load_owed(start)? {
                                break;
                            }
                        }
                        self.link.turn = self.read_ahead(end).await.then(|| Turn::Input {
                            end: time::now() + SLICE,
                        });
                        continue;
                    }
                }
            };
            if let Some(result) = self.link.write_turn(end).await {
                result?;
                self.link.turn = None;
            } else {
                let now = time::now();
                let pause = (pause * 2).min(MAX_SLICE);
                self.link.turn = Some(if self.read_ahead(now).await {
                    Turn::Input { end: now + SLICE }
                } else {
                    Turn::Output {
                        end: now + pause,
                        pause,
                    }
                });
            }
        }
        self.link.turn = None;
        Ok(())
    }

    async fn read_ahead(&mut self, end: Instant) -> bool {
        let Whole { stream, out, .. } = &mut self.link;
        self.inbound.read_ahead(stream, out, end).await
    }

    /// The number of messages accepted by `send` and `queue` so far.
    pub fn accepted(&self) -> u64 {
        self.link.out.accepted
    }

    /// Queue a close frame after all accepted messages. Nothing can be sent
    /// afterwards. Continue with [`recv`](Self::recv) until it returns `None`
    /// to get the messages the peer sent before it noticed. Only the first call
    /// has an effect.
    pub fn start_close(&mut self, frame: impl Into<Option<CloseFrame>>) {
        self.link.out.start_close(frame.into());
    }

    /// Close and wait for the peer, discarding remaining messages. This takes
    /// at most [`Config::close_timeout`] after the close started. A client may
    /// add [`Config::server_close_timeout`].
    ///
    /// The close goes on if the future is dropped. Call `close` or `recv` again
    /// to complete it.
    pub async fn close(&mut self, frame: impl Into<Option<CloseFrame>>) -> Result<(), Error> {
        self.start_close(frame);
        while self.recv().await?.is_some() {}
        Ok(())
    }

    /// The status sent by the peer, once its close frame arrived with one.
    pub fn peer_close(&self) -> Option<&CloseFrame> {
        self.link.out.peer_close.as_ref()
    }

    /// The subprotocol negotiated during the handshake.
    pub fn protocol(&self) -> Option<&str> {
        self.protocol.as_deref()
    }

    /// Divide a stream that has independent directions, for example with
    /// `socket.into_split(Stream::into_split)`. State, including unsent frames, is
    /// preserved. [`Receiver::reunite`] is the reverse.
    pub fn into_split<R: AsyncRead, W: AsyncWrite>(
        self,
        split: impl FnOnce(S) -> (R, W),
    ) -> (Receiver<R, W>, Sender<W>) {
        let (reader, writer) = split(self.link.stream);
        split::pair(
            reader,
            writer,
            self.link.chunk,
            self.link.out,
            self.inbound,
            self.protocol,
        )
    }
}

type TcpReadHalf = OwnedReadHalf<TcpStream>;
type TcpWriteHalf = OwnedWriteHalf<TcpStream>;

impl WebSocket<TcpStream> {
    /// Split a TCP WebSocket into owned receiving and sending halves.
    ///
    /// This preserves the same state as [`Self::into_split`]. Keep polling the
    /// receiver so the connection can process control frames.
    pub fn into_tcp_split(self) -> (Receiver<TcpReadHalf, TcpWriteHalf>, Sender<TcpWriteHalf>) {
        self.into_split(TcpStream::into_split)
    }
}

impl<S> WebSocket<S> {
    /// Record the subprotocol after a handshake done by the caller, for
    /// [`protocol`](Self::protocol). It has no effect on the connection.
    pub fn with_protocol(mut self, protocol: Option<String>) -> Self {
        self.protocol = protocol;
        self
    }

    pub(crate) fn assemble(
        stream: S,
        chunk: Chunk,
        out: Outbound,
        inbound: Inbound,
        protocol: Option<String>,
    ) -> Self {
        let link = Whole {
            stream,
            chunk,
            out,
            retry: None,
            turn: None,
        };
        Self {
            link,
            inbound,
            protocol,
        }
    }

    /// The underlying stream.
    pub fn get_ref(&self) -> &S {
        &self.link.stream
    }
    /// The underlying stream. Reading or writing it directly corrupts the
    /// connection.
    pub fn get_mut(&mut self) -> &mut S {
        &mut self.link.stream
    }
    /// Take the stream back. Unsent frames and buffered input are discarded.
    pub fn into_inner(self) -> S {
        self.link.stream
    }
}

impl<S: AsyncRead + AsyncWrite> Whole<S> {
    fn load(&mut self) -> Result<bool, Error> {
        self.out.load(&mut self.chunk)
    }

    fn load_owed(&mut self, start: u64) -> Result<bool, Error> {
        self.out.load_owed(&mut self.chunk, start)
    }

    // Commit inside the outer wait, before dropping its timer can run a waker destructor.
    fn step(&mut self) -> impl Future<Output = Result<(), Error>> + Send + '_ {
        let out = &mut self.out;
        self.chunk
            .send(&mut self.stream, out.send_timeout, move |chunk, result| {
                out.sent(chunk, result)
            })
    }

    async fn write_turn(&mut self, end: Option<Instant>) -> Option<Result<(), Error>> {
        let Self {
            chunk,
            stream,
            out,
            turn,
            ..
        } = self;
        let mut step = pin!(chunk.send(stream, out.send_timeout, |chunk, result| {
            out.sent(chunk, result)
        }));
        attempt_deferred(step.as_mut(), || {
            end.or_else(|| {
                let end = time::now() + SLICE;
                *turn = Some(Turn::Output { end, pause: SLICE });
                Some(end)
            })
        })
        .await
    }

    fn poll_flush(&mut self, cx: &mut Context<'_>) -> Result<bool, Error> {
        debug_assert!(self.chunk.remaining().is_empty());
        let done = match pin!(unconstrained(self.stream.flush())).poll(cx) {
            Poll::Ready(Err(error)) if error.kind() != io::ErrorKind::Interrupted => {
                self.out.sent(&mut self.chunk, Some(Err(error)))?;
                false
            }
            poll => matches!(poll, Poll::Ready(Ok(()))),
        };
        Ok(self.out.first_flush(&mut self.chunk, done))
    }

    async fn pump(&mut self) -> Result<(), Error> {
        while self.load()? {
            let limit = self.out.send_timeout;
            let result = self
                .chunk
                .send(&mut self.stream, limit, |_, result| result)
                .await;
            self.out.sent(&mut self.chunk, result)?;
            ritsu::coop::checkpoint().await;
        }
        Ok(())
    }
}

impl<S: AsyncRead + AsyncWrite> Link for Whole<S> {
    fn with_out<T>(&mut self, run: impl FnOnce(&mut Outbound) -> T) -> T {
        run(&mut self.out)
    }

    async fn finish(&mut self) {
        // The first attempt may come late. Give the peer another chance.
        for _ in 0..2 {
            let end = self.out.output_deadline();
            if attempt(end, || self.pump()).await.is_some() {
                return;
            }
            ritsu::coop::yield_now().await;
        }
        self.out.halt(Stop::CloseTimeout);
    }

    async fn close_write(&mut self) {
        let _ = unconstrained(self.stream.close_write()).await;
    }

    async fn wait(&mut self, input: &mut Input, wake: Option<Instant>) -> Waited {
        const SHORT: Duration = Duration::from_millis(1);
        let work = self.out.pending() || !self.chunk.is_done();
        if self.out.stopped() || !work {
            self.retry = None;
        } else {
            let now = time::now();
            let pause = self.retry.map(|(_, pause)| pause);
            if self.retry.is_none_or(|(at, _)| at <= now) {
                // Attempt what is possible now. Waiting for the write would keep
                // input from being read.
                let before = self.out.written;
                let done = poll_fn(|cx| Poll::Ready(pin!(self.pump()).poll(cx).is_ready())).await;
                self.retry = (!done).then(|| {
                    let pause = match pause {
                        Some(pause) if self.out.written == before => (pause * 2).min(SLICE),
                        _ => SHORT,
                    };
                    (time::now() + pause, pause)
                });
            }
        }
        let retry = self.retry.map(|(at, _)| at);
        let end = waits::earlier(wake, retry);
        match attempt(end, || unconstrained(input.read(&mut self.stream))).await {
            Some(result) => Waited::Read(result),
            None if waits::receive_expired(wake, end, time::now) => Waited::Expired,
            None => Waited::Changed,
        }
    }
}
