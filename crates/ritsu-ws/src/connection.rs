use crate::{
    frame::Role,
    handshake::{ClientRequest, RequestReader, ServerOptions},
    session::{bounded, receive, Chunk, Config, Inbound, Link, Outbound},
    split::{self, Receiver, Sender},
    CloseFrame, Error, Message, Payload,
};
use ritsu::io::{AsyncRead, AsyncWrite, Transfer};
use std::{
    fmt, io,
    time::{Duration, Instant},
};

/// How long blocked output and input take turns on an undivided stream.
const SLICE: Duration = Duration::from_millis(20);

/// A WebSocket connection over the byte stream `S`.
///
/// # Progress
///
/// Pings are answered, close frames are returned and keepalive runs only while
/// [`recv`](Self::recv) is pending, so keep calling it. A peer that sends
/// without reading can block [`send`](Self::send). Messages that both sides
/// send at the same time can then block each other. Use
/// [`into_split`](Self::into_split) to send and receive concurrently.
///
/// `recv` does not depend on the peer reading. If a reply cannot be written, it
/// alternates between the two directions every 20 milliseconds.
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
/// After [`recv`](Self::recv) returns `None`, take the stream with
/// [`into_inner`](Self::into_inner) to close it in its own way, such as a TLS
/// shutdown. A server should do so at once. A client's last `recv` or `close`
/// waits for that, see [`Config::server_close_timeout`]. After a protocol error, closing a
/// socket with unread input can discard the close frame before the peer reads
/// it. `close_gracefully` of Ritsu's streams avoids that.
pub struct WebSocket<S> {
    link: Whole<S>,
    inbound: Inbound,
    protocol: Option<String>,
}

struct Whole<S> {
    stream: S,
    chunk: Chunk,
    out: Outbound,
    /// Output is blocked. Do not try again before this time.
    retry: Option<Instant>,
}

impl<S> fmt::Debug for WebSocket<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSocket")
            .field("protocol", &self.protocol)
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
    let end = deadline(&config);
    bounded(end, open_server(stream, options, config))
        .await
        .unwrap_or(Err(Error::HandshakeTimeout))
}

async fn open_server<S: AsyncRead + AsyncWrite>(
    mut stream: S,
    options: &ServerOptions,
    config: Config,
) -> Result<WebSocket<S>, Error> {
    let mut reader = RequestReader::new();
    let mut buffer = [0; 4096];
    let (head, rest) = loop {
        let count = fill(&mut stream, &mut buffer).await?;
        match reader.feed(&buffer[..count]) {
            Ok(None) => {}
            Ok(Some((used, head))) => break (head, buffer[used..count].to_vec()),
            Err(error) => {
                let answer: &[u8] =
                    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                Transfer::new(answer).write_all(&mut stream).await?;
                return Err(Error::Request(error));
            }
        }
    };
    match options.respond(&head.as_request()) {
        Ok(upgrade) => {
            let answer = upgrade.to_bytes();
            Transfer::new(&answer[..]).write_all(&mut stream).await?;
            let mut socket = WebSocket::new(stream, Role::Server, config, rest);
            socket.protocol = upgrade.protocol;
            Ok(socket)
        }
        Err(rejection) => {
            let answer = rejection.to_bytes();
            Transfer::new(&answer[..]).write_all(&mut stream).await?;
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
    let end = deadline(&config);
    bounded(end, open_client(stream, request, config))
        .await
        .unwrap_or(Err(Error::HandshakeTimeout))
}

async fn open_client<S: AsyncRead + AsyncWrite>(
    mut stream: S,
    request: &ClientRequest,
    config: Config,
) -> Result<WebSocket<S>, Error> {
    let mut handshake = request.start()?;
    Transfer::new(handshake.request())
        .write_all(&mut stream)
        .await?;
    let mut buffer = [0; 4096];
    loop {
        let count = fill(&mut stream, &mut buffer).await?;
        if let Some((used, protocol)) = handshake.feed(&buffer[..count])? {
            let rest = buffer[used..count].to_vec();
            let mut socket = WebSocket::new(stream, Role::Client, config, rest);
            socket.protocol = protocol;
            return Ok(socket);
        }
    }
}

fn deadline(config: &Config) -> Option<Instant> {
    Instant::now().checked_add(config.handshake_timeout?)
}

async fn fill<S: AsyncRead>(stream: &mut S, buffer: &mut [u8]) -> Result<usize, Error> {
    loop {
        ritsu::coop::checkpoint().await;
        match stream.read(buffer).await {
            Ok(0) => return Err(Error::Eof),
            Ok(count) if count > buffer.len() => {
                return Err(io::Error::from(io::ErrorKind::InvalidData).into())
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return Ok(result?),
        }
    }
}

impl<S: AsyncRead + AsyncWrite> WebSocket<S> {
    /// Use a stream after its handshake. `buffered` holds bytes that were read
    /// beyond the request or response head. They are the first frames.
    pub fn new(stream: S, role: Role, config: Config, buffered: Vec<u8>) -> Self {
        Self {
            link: Whole {
                stream,
                chunk: Chunk::default(),
                out: Outbound::new(role, &config),
                retry: None,
            },
            inbound: Inbound::new(role, &config, buffered),
            protocol: None,
        }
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
        self.ready().await?;
        self.queue(payload)?;
        self.flush().await
    }

    /// Wait until less than [`Config::write_buffer`] bytes are unsent. Dropping
    /// the future has no effect on queued messages.
    pub async fn ready(&mut self) -> Result<(), Error> {
        if !self.link.out.has_room(self.link.chunk.rest().len())? {
            self.link.flush().await?;
        }
        Ok(())
    }

    /// Accept a message without sending it. It is accepted as a whole or, on an
    /// error, not at all. Call [`ready`](Self::ready) first to bound memory.
    pub fn queue<'a>(&mut self, message: impl Into<Payload<'a>>) -> Result<(), Error> {
        self.link.out.queue(message.into())
    }

    /// Hand all queued frames to the stream. Dropping the future keeps the rest
    /// queued. A stream with an own buffer, such as TLS, may need a flush of
    /// its own through [`get_mut`](Self::get_mut).
    pub async fn flush(&mut self) -> Result<(), Error> {
        self.link.flush().await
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

    /// The subprotocol negotiated by [`accept`] or [`connect`].
    pub fn protocol(&self) -> Option<&str> {
        self.protocol.as_deref()
    }

    /// Divide a stream that has independent directions. `split` turns it into
    /// a reader and a writer, for example with its `into_split` method. State,
    /// including unsent frames, is preserved.
    pub fn into_split<R: AsyncRead, W: AsyncWrite>(
        self,
        split: impl FnOnce(S) -> (R, W),
    ) -> (Receiver<R, W>, Sender<W>) {
        let (reader, writer) = split(self.link.stream);
        split::pair(reader, writer, self.link.chunk, self.link.out, self.inbound)
    }
}

impl<S> WebSocket<S> {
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

impl<S: AsyncRead + AsyncWrite> Link for Whole<S> {
    fn with_out<T>(&mut self, run: impl FnOnce(&mut Outbound) -> T) -> T {
        run(&mut self.out)
    }

    async fn flush(&mut self) -> Result<(), Error> {
        loop {
            ritsu::coop::checkpoint().await;
            if self.chunk.rest().is_empty() && !self.out.refill(&mut self.chunk)? {
                self.retry = None;
                return Ok(());
            }
            let limit = self.out.send_timeout;
            let result = self.chunk.write(&mut self.stream, limit).await;
            self.out.wrote(&mut self.chunk, result)?;
        }
    }

    async fn wait(
        &mut self,
        buffer: &mut [u8],
        mut wake: Option<Instant>,
    ) -> Option<io::Result<usize>> {
        if self.out.pending() || !self.chunk.rest().is_empty() {
            let now = Instant::now();
            // The stream allows only one operation at a time. Waiting for the
            // write alone would block forever if the peer waits for us to read.
            if self.retry.is_none_or(|at| at <= now) {
                let slice = now + SLICE;
                let end = wake.map_or(slice, |wake| wake.min(slice));
                if bounded(Some(end), self.flush()).await.is_err() {
                    self.retry = Some(Instant::now() + SLICE);
                }
            }
            wake = wake.into_iter().chain(self.retry).min();
        }
        bounded(wake, self.stream.read(buffer)).await.ok()
    }
}
