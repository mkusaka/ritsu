//! Independent receive and send handles over a divided stream.
use crate::{
    session::{bounded, receive, Chunk, Inbound, Link, Outbound},
    CloseFrame, Error, Message, Payload,
};
use ritsu::{
    future::race,
    io::{AsyncRead, AsyncWrite},
    primitives::Event,
};
use std::{
    fmt, io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

include!("port_steps.rs");
macro_rules! port_items { ($($item:item)*) => { $($item)* }; }
port_steps!(port_items);

/// The writer and the chunk it is sending. They move together, so whoever
/// holds the writer continues a partial frame first.
struct Port<W> {
    writer: W,
    chunk: Chunk,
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
}

impl<W> Shared<W> {
    fn lock(&self) -> MutexGuard<'_, State<W>> {
        // State changes do not run foreign code, so poison carries no meaning.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn has_residue(&self) -> bool {
        let state = self.lock();
        // While the port is away, its holder is responsible for the rest.
        let port = state.port.as_ref();
        port.is_some_and(|port| state.out.pending() || !port.chunk.rest().is_empty())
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
    async fn flush(&self) -> Result<(), Error> {
        let mut lease = self.lease().await;
        let Some(port) = &mut lease.port else {
            return Ok(());
        };
        let limit = self.lock().out.send_timeout;
        loop {
            ritsu::coop::checkpoint().await;
            if port.chunk.rest().is_empty() && !self.lock().out.refill(&mut port.chunk)? {
                return Ok(());
            }
            let result = port.chunk.write(&mut port.writer, limit).await;
            self.lock().out.wrote(&mut port.chunk, result)?;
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
        self.shared.released.notify_all();
        if self.shared.has_residue() {
            self.shared.residue.notify_all();
        }
    }
}

pub(crate) fn pair<R, W>(
    reader: R,
    writer: W,
    chunk: Chunk,
    out: Outbound,
    inbound: Inbound,
) -> (Receiver<R, W>, Sender<W>) {
    let port = Some(Port { writer, chunk });
    let shared = Arc::new(Shared {
        state: Mutex::new(State { port, out }),
        released: Event::new(),
        residue: Event::new(),
    });
    let receiver = Receiver {
        link: Half {
            reader,
            shared: shared.clone(),
        },
        inbound,
    };
    (receiver, Sender(shared))
}

struct Half<R, W> {
    reader: R,
    shared: Arc<Shared<W>>,
}

/// The receiving side of a divided connection.
///
/// It also answers pings, completes the closing handshake, runs the keepalive
/// and sends what a cancelled send left behind. It does so while
/// [`recv`](Self::recv) is pending, even after the [`Sender`] is dropped.
pub struct Receiver<R, W> {
    link: Half<R, W>,
    inbound: Inbound,
}

/// The sending side of a divided connection.
///
/// If the [`Receiver`] is dropped, sending still works, but pings are no longer
/// answered and a close by the peer goes unnoticed.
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
        self.link.shared.lock().out.start_close(frame.into());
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
        let room = {
            let state = self.0.lock();
            let port = state.port.as_ref();
            state
                .out
                .has_room(port.map_or(0, |port| port.chunk.rest().len()))?
        };
        if !room {
            self.0.flush().await?;
        }
        Ok(())
    }

    /// Accept a message without waiting. It is accepted as a whole or, on an
    /// error, not at all. A pending receive starts to send it, otherwise it
    /// waits for [`flush`](Self::flush).
    pub fn queue<'a>(&mut self, message: impl Into<Payload<'a>>) -> Result<(), Error> {
        self.0.lock().out.queue(message.into())?;
        self.0.residue.notify_all();
        Ok(())
    }

    /// Hand all queued frames to the stream. Dropping the future keeps the rest
    /// queued.
    pub async fn flush(&mut self) -> Result<(), Error> {
        self.0.flush().await
    }

    /// The number of messages accepted by `send` and `queue` so far.
    pub fn accepted(&self) -> u64 {
        self.0.lock().out.accepted
    }

    /// Send a close frame after all accepted messages. The [`Receiver`]
    /// observes the end of the closing handshake. Dropping the future does not
    /// revoke the close.
    pub async fn close(&mut self, frame: impl Into<Option<CloseFrame>>) -> Result<(), Error> {
        self.0.lock().out.start_close(frame.into());
        // A pending receive must learn about the deadline.
        self.0.residue.notify_all();
        self.0.flush().await
    }
}

impl<R: AsyncRead, W: AsyncWrite> Link for Half<R, W> {
    fn with_out<T>(&mut self, run: impl FnOnce(&mut Outbound) -> T) -> T {
        run(&mut self.shared.lock().out)
    }

    async fn flush(&mut self) -> Result<(), Error> {
        self.shared.flush().await
    }

    async fn wait(
        &mut self,
        buffer: &mut [u8],
        wake: Option<Instant>,
    ) -> Option<io::Result<usize>> {
        let shared = &self.shared;
        let residue = shared.residue.listen();
        let output = async {
            if shared.has_residue() {
                // An error stays recorded. Input may still be readable.
                let _ = shared.flush().await;
            } else {
                residue.await;
            }
            None
        };
        let input = async { Some(self.reader.read(buffer).await) };
        // Output first, so that a flood of input cannot starve replies.
        bounded(wake, race(output, input)).await.ok().flatten()
    }
}
