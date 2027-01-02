//! Independent receive and send handles over a divided stream.
use crate::{
    session::{attempt, receive, Chunk, Inbound, Input, Link, Outbound, Stop, Waited},
    CloseFrame, Error, Message, Payload, WebSocket,
};
use ritsu::{
    coop::unconstrained,
    io::{AsyncRead, AsyncWrite},
    sync::Event,
};
use std::{
    fmt,
    future::{poll_fn, Future},
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::Poll,
    time::Instant,
};

#[path = "port_steps.rs"]
mod port_steps;
use port_steps::{has_residue, restore_port, take_port};

/// The writer and the chunk it is sending. They move together, so whoever
/// holds the writer continues a partial frame first.
struct Port<W> {
    writer: W,
    chunk: Chunk,
}

type Limits = (Option<Instant>, bool);

/// What a waiting side takes into account.
fn limits(out: &Outbound) -> Limits {
    (out.output_deadline(), out.stopped())
}

struct State<W> {
    /// Absent while one side writes.
    port: Option<Port<W>>,
    out: Outbound,
}

struct Shared<W> {
    state: Mutex<State<W>>,
    /// The port was returned.
    released: Event,
    /// Output is pending and nobody is writing it.
    residue: Event,
    /// A close started or output stopped, so limits on waiting changed.
    changed: Event,
}

impl<W> Shared<W> {
    fn lock(&self) -> MutexGuard<'_, State<W>> {
        // State changes do not run foreign code, so poison carries no meaning.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Change the state and tell everyone who waits under other assumptions.
    fn with<T>(&self, run: impl FnOnce(&mut Outbound) -> T) -> T {
        let mut state = self.lock();
        let before = limits(&state.out);
        let result = run(&mut state.out);
        let after = limits(&state.out);
        drop(state);
        port_steps::signal_change(&mut &*self, before.0 != after.0, before.1, after.1);
        result
    }

    fn has_residue(&self) -> bool {
        let state = self.lock();
        // While the port is away, its holder is responsible for the rest.
        let port = state.port.as_ref();
        has_residue(
            state.out.stopped(),
            port.map(|port| port.chunk.is_done()),
            state.out.pending(),
        )
    }

    async fn lease(&self) -> Lease<'_, W> {
        loop {
            let released = self.released.listen();
            if let Some(port) = take_port(&mut self.lock().port) {
                return Lease {
                    shared: self,
                    port: Some(port),
                };
            }
            released.await;
        }
    }
}

impl<W: AsyncWrite> Shared<W> {
    async fn pump(&self) -> Result<(), Error> {
        let mut lease = self.lease().await;
        let Some(port) = &mut lease.port else {
            return Ok(());
        };
        let (limit, start) = {
            let state = self.lock();
            (state.out.send_timeout, state.out.flushes)
        };
        while self.with(|out| out.load_owed(&mut port.chunk, start))? {
            let result = port
                .chunk
                .send(&mut port.writer, limit, |_, result| result)
                .await;
            self.with(|out| out.sent(&mut port.chunk, result))?;
            ritsu::coop::checkpoint().await;
        }
        Ok(())
    }

    /// Send everything pending. The end of the connection and the deadline of
    /// a close interrupt a blocked write and the wait for the port.
    async fn flush(&self) -> Result<(), Error> {
        let mut probed = false;
        loop {
            let changed = self.changed.listen();
            let (end, stopped) = limits(&self.lock().out);
            if stopped {
                // Report whether the messages got out before the end.
                return self.with(|out| out.load(&mut Chunk::empty())).map(|_| ());
            }
            let mut pump = pin!(self.pump());
            let mut changed = pin!(changed);
            let either = poll_fn(|cx| match pump.as_mut().poll(cx) {
                Poll::Ready(result) => Poll::Ready(Some(result)),
                Poll::Pending => changed.as_mut().poll(cx).map(|()| None),
            });
            match attempt(end, || either).await {
                Some(Some(result)) => return result,
                Some(None) => {}
                None if probed => self.with(|out| out.halt(Stop::CloseTimeout)),
                None => {
                    // This may have started late. Give the peer another chance.
                    probed = true;
                    ritsu::coop::yield_now().await;
                }
            }
        }
    }
}

/// Exclusive use of the port. Dropping it, also by cancellation, returns the
/// port with the exact position of the current chunk.
struct Lease<'a, W> {
    shared: &'a Shared<W>,
    port: Option<Port<W>>,
}

impl<W> Drop for Lease<'_, W> {
    fn drop(&mut self) {
        restore_port(&mut self.shared.lock().port, &mut self.port);
        port_steps::release(&mut self.shared);
    }
}

impl<W> port_steps::Signals for &Shared<W> {
    fn changed(&mut self) {
        self.changed.notify_all();
    }
    fn released(&mut self) {
        self.released.notify_all();
    }
    fn pending(&self) -> bool {
        self.has_residue()
    }
    fn residue(&mut self) {
        self.residue.notify_all();
    }
}

pub(crate) fn pair<R, W>(
    reader: R,
    writer: W,
    chunk: Chunk,
    out: Outbound,
    inbound: Inbound,
    protocol: Option<String>,
) -> (Receiver<R, W>, Sender<W>) {
    let port = Some(Port { writer, chunk });
    let shared = Arc::new(Shared {
        state: Mutex::new(State { port, out }),
        released: Event::new(),
        residue: Event::new(),
        changed: Event::new(),
    });
    let receiver = Receiver {
        link: Half {
            reader,
            shared: Owner(Some(shared.clone())),
            seen: (None, false),
        },
        inbound,
        protocol,
    };
    (receiver, Sender(shared))
}

#[test]
fn split_conversions_can_inspect_the_other_half() {
    use crate::{frame::Role, Config};
    struct Sink;
    impl AsyncWrite for Sink {
        async fn write<'a>(&'a mut self, bytes: &'a [u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
    }
    impl AsyncRead for Sink {
        async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> std::io::Result<usize> {
            Ok(0)
        }
    }
    struct Inspect<'a>(&'a Shared<Sink>);
    impl From<Inspect<'_>> for Payload<'static> {
        fn from(value: Inspect<'_>) -> Self {
            assert!(value.0.state.try_lock().is_ok());
            Payload::Text("ok")
        }
    }
    impl From<Inspect<'_>> for Option<CloseFrame> {
        fn from(value: Inspect<'_>) -> Self {
            assert!(value.0.state.try_lock().is_ok());
            None
        }
    }
    let socket = WebSocket::new(Sink, Role::Server, Config::default(), vec![]).unwrap();
    let (mut rx, mut tx) = socket.into_split(|_| (Sink, Sink));
    tx.queue(Inspect(&rx.link.shared)).unwrap();
    rx.start_close(Inspect(&tx.0));
    ritsu::LocalExecutor::new()
        .run_until(tx.close(Inspect(&rx.link.shared)))
        .unwrap();
}

struct Half<R, W> {
    reader: R,
    shared: Owner<W>,
    /// The limits at the last look at the state.
    seen: Limits,
}

/// Ends the connection when the receiver is dropped, because nobody would
/// notice its end any more.
struct Owner<W>(Option<Arc<Shared<W>>>);

impl<W> std::ops::Deref for Owner<W> {
    type Target = Shared<W>;
    fn deref(&self) -> &Shared<W> {
        self.0.as_deref().expect("present until reunited")
    }
}

impl<W> Drop for Owner<W> {
    fn drop(&mut self) {
        if let Some(shared) = &self.0 {
            shared.with(|out| out.halt(Stop::Ended));
        }
    }
}

/// The receiving side of a divided connection.
///
/// It also answers pings, completes the closing handshake, runs the keepalive
/// and sends what a cancelled send left behind. It does so while
/// [`recv`](Self::recv) is pending, even after the [`Sender`] is dropped.
///
/// As with [`WebSocket`](crate::WebSocket#closing), the end reported by `recv`
/// includes the end of the stream for writing.
///
/// Dropping the receiver earlier cuts the connection off. The sender then fails with
/// [`Error::Closed`]. So does a blocked send when [`recv`](Self::recv) reports
/// the end of the connection for any reason.
pub struct Receiver<R, W> {
    link: Half<R, W>,
    inbound: Inbound,
    protocol: Option<String>,
}

/// The sending side of a divided connection.
///
/// A send that waits for the peer or for the writer ends with the connection.
/// The [`Receiver`] detects that end, so keep it receiving.
pub struct Sender<W>(Arc<Shared<W>>);

impl<R, W> fmt::Debug for Receiver<R, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Receiver(..)")
    }
}
impl<W> fmt::Debug for Sender<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sender(..)")
    }
}

/// The two sides belong to different connections. Both are returned unchanged.
pub struct ReuniteError<R, W>(pub Receiver<R, W>, pub Sender<W>);

impl<R, W> fmt::Debug for ReuniteError<R, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReuniteError(..)")
    }
}
impl<R, W> fmt::Display for ReuniteError<R, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the two sides belong to different connections")
    }
}
impl<R, W> std::error::Error for ReuniteError<R, W> {}

impl<R, W> Receiver<R, W> {
    /// Undo [`WebSocket::into_split`](crate::WebSocket::into_split). `join` makes
    /// a stream of the reader and the writer. State, including unsent frames, is
    /// preserved.
    ///
    /// To get only the halves back, pass `|reader, writer| (reader, writer)` and
    /// call [`into_inner`](crate::WebSocket::into_inner) on the result.
    // The other variant is larger, and an error is a mistake in the program.
    #[allow(clippy::result_large_err)]
    pub fn reunite<S>(
        mut self,
        sender: Sender<W>,
        join: impl FnOnce(R, W) -> S,
    ) -> Result<WebSocket<S>, ReuniteError<R, W>> {
        if !std::ptr::eq(&*self.link.shared, &*sender.0) {
            return Err(ReuniteError(self, sender));
        }
        // Without its reference the owner does not end the connection.
        drop(self.link.shared.0.take());
        let shared = Arc::into_inner(sender.0).expect("one receiver and one sender");
        let state = shared.state.into_inner();
        let State { port, out } = state.unwrap_or_else(PoisonError::into_inner);
        // Futures that hold the port borrow one of the two sides.
        let Port { writer, chunk } = port.expect("no operation is running");
        let stream = join(self.link.reader, writer);
        Ok(WebSocket::assemble(
            stream,
            chunk,
            out,
            self.inbound,
            self.protocol,
        ))
    }

    /// The subprotocol negotiated during the handshake.
    pub fn protocol(&self) -> Option<&str> {
        self.protocol.as_deref()
    }
}

impl<R: AsyncRead, W: AsyncWrite> Receiver<R, W> {
    /// Receive the next message. `None` means that both sides have closed.
    ///
    /// Dropping the future loses no message. The next call continues.
    pub async fn recv(&mut self) -> Result<Option<Message>, Error> {
        receive(&mut self.link, &mut self.inbound).await
    }

    /// Queue a close frame after all accepted messages. See
    /// [`WebSocket::start_close`](crate::WebSocket::start_close).
    pub fn start_close(&mut self, frame: impl Into<Option<CloseFrame>>) {
        let frame = frame.into();
        self.link.shared.with(|out| out.start_close(frame));
    }

    /// Close and wait for the peer, discarding remaining messages. See
    /// [`WebSocket::close`](crate::WebSocket::close) for limits and
    /// cancellation.
    pub async fn close(&mut self, frame: impl Into<Option<CloseFrame>>) -> Result<(), Error> {
        self.start_close(frame);
        while self.recv().await?.is_some() {}
        Ok(())
    }

    /// The status sent by the peer, once its close frame arrived with one.
    pub fn peer_close(&self) -> Option<CloseFrame> {
        self.link.shared.lock().out.peer_close.clone()
    }
}

impl<W: AsyncWrite> Sender<W> {
    /// Send one message. See [`WebSocket::send`](crate::WebSocket::send) for
    /// what happens on cancellation. The [`Receiver`] sends the rest of a
    /// queued message if this side does not continue.
    pub async fn send(&mut self, message: impl Into<Payload<'_>>) -> Result<(), Error> {
        let payload = message.into();
        self.ready().await?;
        self.queue(payload)?;
        self.flush().await
    }

    /// Wait until the unsent bytes are below
    /// [`Config::write_buffer`](crate::Config::write_buffer). Dropping the
    /// future has no effect on queued messages.
    pub async fn ready(&mut self) -> Result<(), Error> {
        let room = self.0.lock().out.has_room()?;
        if !room {
            self.0.flush().await?;
        }
        Ok(())
    }

    /// Accept a message without waiting. It is accepted as a whole or, on an
    /// error, not at all. A pending receive starts to send it, otherwise it
    /// waits for [`flush`](Self::flush).
    pub fn queue<'a>(&mut self, message: impl Into<Payload<'a>>) -> Result<(), Error> {
        let payload = message.into();
        self.0.lock().out.queue(payload)?;
        self.0.residue.notify_all();
        Ok(())
    }

    /// Hand all queued frames to the stream and flush it. Dropping the future
    /// keeps the rest queued.
    ///
    /// Answers to pings that arrive meanwhile may be left to the receiver.
    ///
    /// An error means that at least one accepted message was not handed over
    /// completely. If the connection ended after the last one was, this succeeds.
    pub async fn flush(&mut self) -> Result<(), Error> {
        self.0.flush().await
    }

    /// The number of messages accepted by `send` and `queue` so far.
    pub fn accepted(&self) -> u64 {
        self.0.lock().out.accepted
    }

    /// Send a close frame after all accepted messages, within
    /// [`Config::close_timeout`](crate::Config::close_timeout). The [`Receiver`]
    /// observes the end of the closing handshake. Dropping the future does not
    /// revoke the close.
    pub async fn close(&mut self, frame: impl Into<Option<CloseFrame>>) -> Result<(), Error> {
        let frame = frame.into();
        self.0.with(|out| out.start_close(frame));
        self.0.residue.notify_all();
        let _ = self.0.flush().await;
        self.0.lock().out.close_result()
    }
}

impl<R: AsyncRead, W: AsyncWrite> Link for Half<R, W> {
    fn with_out<T>(&mut self, run: impl FnOnce(&mut Outbound) -> T) -> T {
        let (result, seen) = self.shared.with(|out| {
            let result = run(out);
            (result, limits(out))
        });
        self.seen = seen;
        result
    }

    async fn finish(&mut self) {
        // An error stays recorded.
        let _ = self.shared.flush().await;
    }

    async fn close_write(&mut self) {
        // A blocked sender returns the port, because the connection has ended.
        let mut lease = self.shared.lease().await;
        if let Some(port) = &mut lease.port {
            let _ = unconstrained(port.writer.close_write()).await;
        }
    }

    async fn wait(&mut self, input: &mut Input, wake: Option<Instant>) -> Waited {
        let shared = &self.shared;
        let mut changed = pin!(shared.changed.listen());
        // The sender may have changed something since `wake` was computed.
        let current = limits(&shared.lock().out);
        if port_steps::stale(current.0 != self.seen.0, self.seen.1, current.1) {
            return Waited::Changed;
        }
        let mut output = pin!(async {
            loop {
                let residue = shared.residue.listen();
                if shared.has_residue() {
                    let _ = shared.flush().await;
                } else {
                    residue.await;
                }
                ritsu::coop::checkpoint().await;
            }
        });
        let mut input = pin!(unconstrained(input.read(&mut self.reader)));
        let both = poll_fn(|cx| {
            // Input gets the budget first, and output still gets a turn when
            // there is always input. Neither can starve the other.
            let input = input.as_mut().poll(cx);
            let _ = output.as_mut().poll(cx);
            match input {
                Poll::Ready(result) => Poll::Ready(Waited::Read(result)),
                Poll::Pending => changed.as_mut().poll(cx).map(|()| Waited::Changed),
            }
        });
        attempt(wake, || both).await.unwrap_or(Waited::Expired)
    }
}
