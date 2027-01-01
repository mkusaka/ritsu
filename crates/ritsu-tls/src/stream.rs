use crate::{
    transport::Transport,
    wire::{Receiver, Sender, Side, Task, Wakers},
};
use ritsu::io::{append_from, AsyncRead, AsyncWrite, Transfer};
use rustls::{
    pki_types::CertificateDer, Connection, HandshakeKind, InvalidMessage, ProtocolVersion,
};
use std::{
    fmt,
    future::{poll_fn, Future},
    io::{self, Read, Write},
    pin::pin,
    sync::{Arc, Mutex},
    task::{ready, Context, Poll, Waker},
};

mod meter;
mod output;
mod poll;
mod send_slot;
mod session_steps;
mod steps;
pub(crate) mod window;

/// An established TLS connection over the byte stream `S`.
///
/// # Buffering
///
/// [`write`](Self::write) can return before the inner stream takes the new
/// records. The next write, read, flush or shutdown resumes sending them. Call
/// [`flush`](Self::flush) before waiting for anything other than this stream,
/// and [`shutdown`](Self::shutdown) before dropping it. Dropping it earlier
/// can discard the end of an accepted write. EOF without `close_notify`
/// is a truncation error.
///
/// [`PollRead`](ritsu::io::PollRead) and [`PollWrite`](ritsu::io::PollWrite) work
/// alike if the inner reader has `PollRead`. `ritsu-compat` runs hyper on them.
///
/// A new write waits until all earlier records are sent. This bounds output to
/// one batch of about 64 KiB. Input is bounded by one 18 KiB buffer plus what
/// rustls needs to assemble and decrypt a record or handshake message.
///
/// # Records without data
///
/// Records that carry no application data, such as session tickets or only padding,
/// are limited: each costs its size plus 64 bytes out of 256 KiB, so small records
/// fail the stream with `InvalidData` after about 69 KB of them without data in
/// between. Each 16 bytes of data make up for one byte of that cost.
///
/// # Full duplex
///
/// A read returns data even while records are blocked, and sends them in the
/// meantime. [`split`](Self::split) and [`into_split`](Self::into_split) let one
/// future read while another writes. For large simultaneous sends, both peers
/// must also drive reads. See [`Unsplit`](crate::Unsplit) for shared access.
///
/// # Cancellation
///
/// Every method may be dropped at any await point.
///
/// - A dropped write accepted none of its bytes. Repeating it cannot duplicate
///   plaintext, so `Transfer` and `CopyState` can resume on this stream.
/// - Records are sent by an operation stored in this value, not in the future.
///   The next call of either half resumes it. Records are never torn, repeated
///   or reordered, even if the inner write suspends after unreported progress.
/// - A dropped read loses no plaintext. A later read returns it. Ciphertext is
///   recorded in the same poll in which the inner stream delivers it. The inner
///   stream must not consume bytes and then suspend. Otherwise cancellation
///   can lose ciphertext and later reads can fail.
pub struct TlsStream<S: Transport> {
    read: TlsReadHalf<S>,
    write: TlsWriteHalf<S>,
    facts: Facts,
}

/// The reading half of a [`TlsStream`].
pub struct TlsReadHalf<S: Transport> {
    receiver: Receiver<S::Reader>,
    meter: meter::Meter,
    /// Failed after plaintext that a poll returned first. A socket reports an
    /// error only once.
    deferred: Option<io::Error>,
    shared: Arc<Shared<S::Writer>>,
}

/// The writing half of a [`TlsStream`].
///
/// Dropping it neither sends `close_notify` nor closes the inner writer, which
/// lives as long as either half. Call [`shutdown`](Self::shutdown) first.
pub struct TlsWriteHalf<S: Transport> {
    complete: steps::Complete<Arc<Shared<S::Writer>>>,
}

struct Shared<W> {
    sender: Mutex<SendSlot<W>>,
    session: Mutex<Session>,
}

type SendSlot<W> = send_slot::SendSlot<Sender<W>, Waker>;

impl<W> send_slot::Fanout for Sender<W> {
    type Listeners = Arc<Wakers>;
}

impl<W: AsyncWrite + 'static> send_slot::SendState for Sender<W> {
    fn listeners(&self) -> Arc<Wakers> {
        self.wakers.clone()
    }
    fn idle(&self) -> bool {
        self.is_idle()
    }
}

struct Gate<'a, W> {
    mutex: &'a Mutex<SendSlot<W>>,
    guard: Option<std::sync::MutexGuard<'a, SendSlot<W>>>,
}

impl<'a, W> Gate<'a, W> {
    fn new(mutex: &'a Mutex<SendSlot<W>>) -> Self {
        Self { mutex, guard: None }
    }
}

impl<W: AsyncWrite + 'static> send_slot::SlotTypes for Gate<'_, W> {
    type Sender = Sender<W>;
    type Waiter = Waker;
}

impl<W: AsyncWrite + 'static> send_slot::Gate for Gate<'_, W> {
    fn lock(&mut self) -> &mut SendSlot<W> {
        self.guard = Some(self.mutex.lock().unwrap());
        self.guard.as_deref_mut().unwrap()
    }
    fn unlock(&mut self) {
        self.guard = None;
    }
    fn duplicate(&mut self, w: &Waker) -> Waker {
        w.clone()
    }
    fn retire(&mut self, w: Waker) {
        drop(w);
    }
    fn wake(&mut self, w: Waker) {
        w.wake();
    }
    fn broadcast(&mut self, n: Arc<Wakers>) {
        n.wake_all();
    }
}

struct Sending<'a, W: AsyncWrite + 'static> {
    slot: &'a Mutex<SendSlot<W>>,
    sender: Option<Sender<W>>,
}

impl<W: AsyncWrite + 'static> Drop for Sending<'_, W> {
    fn drop(&mut self) {
        send_slot::release(&mut Gate::new(self.slot), &mut self.sender);
    }
}

struct Session {
    conn: Connection,
    failure: Option<rustls::Error>,
    closed: bool,
}

/// Results of the handshake, which never change afterwards.
#[derive(Debug)]
struct Facts {
    alpn: Option<Vec<u8>>,
    certificates: Option<Vec<CertificateDer<'static>>>,
    server_name: Option<String>,
    version: Option<ProtocolVersion>,
    kind: Option<HandshakeKind>,
}

impl Facts {
    fn new(conn: &Connection) -> Self {
        Self {
            alpn: conn.alpn_protocol().map(<[u8]>::to_vec),
            certificates: conn.peer_certificates().map(<[_]>::to_vec),
            server_name: match conn {
                Connection::Server(conn) => conn.server_name().map(str::to_owned),
                Connection::Client(_) => None,
            },
            version: conn.protocol_version(),
            kind: conn.handshake_kind(),
        }
    }
}

/// Plaintext is taken after this much of it or of input. rustls takes no input while it
/// holds more than 16 KiB.
const BATCH: usize = 4096;

pub(crate) fn tls_error(error: rustls::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

pub(crate) fn oversized() -> rustls::Error {
    rustls::Error::InvalidMessage(InvalidMessage::HandshakePayloadTooLarge)
}

impl output::Queue for Connection {
    fn wants_write(&self) -> bool {
        rustls::CommonState::wants_write(self)
    }

    fn append(&mut self, buffer: &mut Vec<u8>) {
        // Writing to a vector cannot fail.
        let _ = self.write_tls(buffer);
    }
}

impl steps::Notify for Connection {
    fn notify(&mut self) {
        self.send_close_notify();
    }
}

/// A connection and the length of the plaintext that it holds.
struct Reading<'a>(&'a mut Connection, usize);

impl session_steps::Packets<rustls::Error> for Reading<'_> {
    fn ingest(&mut self, mut bytes: &[u8]) -> Result<usize, rustls::Error> {
        // A full buffer without a complete message is not latched by rustls.
        self.0.read_tls(&mut bytes).map_err(|_| oversized())
    }

    fn process(&mut self) -> Option<rustls::Error> {
        match self.0.process_new_packets() {
            Ok(state) => self.1 = state.plaintext_bytes_to_read(),
            Err(error) => return Some(error),
        }
        None
    }
}

impl session_steps::Error<io::Error> for rustls::Error {
    fn convert(&self) -> io::Error {
        tls_error(self.clone())
    }

    fn closed() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "write after TLS shutdown")
    }
}

impl Session {
    /// Plaintext, the end of it, or a failure after it. None needs more input.
    fn take(&mut self, dst: &mut [u8]) -> Option<io::Result<usize>> {
        let read = match self.conn.reader().read(dst) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
            result => Some(result),
        };
        session_steps::take(read, &self.failure)
    }

    /// Take records until there is some plaintext, or enough work without any. The first
    /// call to rustls is unconditional: empty input tells it about EOF, and a caller
    /// takes zero for EOF.
    fn feed(&mut self, meter: &mut meter::Meter, input: &[u8]) -> (usize, bool) {
        let mut used = 0;
        let mut held = 0;
        loop {
            let record = meter.record(&input[used..]);
            let established = !self.conn.is_handshaking();
            // The size of an empty record, which costs little.
            let empty = match self.conn.protocol_version() {
                Some(ProtocolVersion::TLSv1_3) => 22,
                _ => 29,
            };
            let mut conn = Reading(&mut self.conn, held);
            let (count, failed) = session_steps::feed(&mut conn, &mut self.failure, record);
            let gained = conn.1 - held;
            held = conn.1;
            used += count;
            if failed {
                return (used, true);
            }
            if let Some(size) = meter.advance(&record[..count]) {
                if gained > 0 {
                    meter.data(gained);
                } else if established && size > empty && !meter.quiet(size) {
                    self.failure = Some(rustls::Error::General("too little data".into()));
                    return (used, true);
                }
            }
            if used == input.len() || meter.is_tired() || (held > 0 && used.max(held) >= BATCH) {
                return (used, false);
            }
        }
    }

    fn writable(&self) -> io::Result<()> {
        session_steps::writable(&self.failure, self.closed)
    }
}

struct Batch<'a, 'cx, W> {
    shared: &'a Shared<W>,
    sender: &'a mut Sender<W>,
    cx: &'a mut Context<'cx>,
    side: Side,
}

impl<'a, W: AsyncWrite + 'static> output::Records for Batch<'a, '_, W> {
    type Guard = std::sync::MutexGuard<'a, Session>;

    fn poll_idle(&mut self) -> bool {
        self.sender.poll_idle(self.cx, self.side).is_ready()
    }

    fn failed(&self) -> bool {
        self.sender.failed()
    }

    fn collect(&mut self, guard: Option<Self::Guard>) -> bool {
        let mut session = guard.unwrap_or_else(|| self.shared.session.lock().unwrap());
        output::drain(&mut session.conn, &mut self.sender.buffer);
        drop(session);
        if self.sender.is_closed() {
            // Such as an alert for invalid input after close_write.
            self.sender.buffer.clear();
        }
        !self.sender.buffer.is_empty()
    }

    fn start(&mut self) {
        self.sender.start(Task::Records);
    }
}

impl<W: AsyncWrite + 'static> output::Writer<io::IoSlice<'_>, io::Error> for Batch<'_, '_, W> {
    fn writable(&self) -> io::Result<()> {
        self.shared.session.lock().unwrap().writable()
    }

    fn check(&mut self) -> io::Result<()> {
        self.sender.check()
    }

    fn accept(&mut self, parts: &[io::IoSlice<'_>]) -> (io::Result<usize>, Self::Guard) {
        // Exhausted TLS 1.2 keys fail this and queue close_notify.
        let mut session = self.shared.session.lock().unwrap();
        (session.conn.writer().write_vectored(parts), session)
    }
}

impl<W: AsyncWrite + 'static> Shared<W> {
    // The transport may synchronously wake a task that polls the other half.
    fn sending(&self, cx: &Context<'_>) -> Poll<Sending<'_, W>> {
        match send_slot::acquire(&mut Gate::new(&self.sender), cx.waker()) {
            Some(sender) => Poll::Ready(Sending {
                slot: &self.sender,
                sender: Some(sender),
            }),
            None => Poll::Pending,
        }
    }

    /// Send all queued records. Ready once idle or failed.
    fn poll_records(&self, sender: &mut Sender<W>, cx: &mut Context<'_>, side: Side) -> Poll<()> {
        if output::records(&mut Batch {
            shared: self,
            sender,
            cx,
            side,
        }) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn failure(&self) -> io::Result<()> {
        match &self.session.lock().unwrap().failure {
            Some(error) => Err(tls_error(error.clone())),
            None => Ok(()),
        }
    }

    /// Send what the inner stream takes now, without waiting for the rest.
    fn push(&self, cx: &mut Context<'_>, side: Side) {
        use send_slot::Gate as _;
        let mut gate = Gate::new(&self.sender);
        let slot = gate.lock();
        if slot.extractable() {
            // Never wait for the session while holding the sender mutex.
            if let Ok(session) = self.session.try_lock() {
                if send_slot::skip_push(slot, &session.conn) {
                    drop(session);
                    gate.unlock();
                    return;
                }
            }
        }
        let sender = slot.probe();
        if let Some(sender) = send_slot::finish_acquire(&mut gate, cx.waker(), sender) {
            let mut loan = Sending {
                slot: &self.sender,
                sender: Some(sender),
            };
            let _ = self.poll_records(loan.sender.as_mut().unwrap(), cx, side);
        }
    }

    fn poll_flush(&self, cx: &mut Context<'_>, side: Side) -> Poll<io::Result<()>> {
        // Borrow the return slot instead of moving the whole sender again.
        let Poll::Ready(ref mut loan) = self.sending(cx) else {
            return Poll::Pending;
        };
        let sender = loan.sender.as_mut().unwrap();
        ready!(self.poll_records(sender, cx, side));
        sender.poll_flush(cx, side)
    }

    async fn flush(&self) -> io::Result<()> {
        poll_fn(|cx| self.poll_flush(cx, Side::Write)).await
    }

    /// Wait for input, and send pending records meanwhile.
    fn poll_input(
        &self,
        cx: &mut Context<'_>,
        mut fill: impl FnMut(&mut Context<'_>) -> Poll<io::Result<()>>,
    ) -> Poll<io::Result<()>> {
        self.push(cx, Side::Read);
        if let Poll::Ready(result) = fill(cx) {
            return Poll::Ready(result);
        }
        // The read may have asked the send for an unsplit stream. Let it
        // answer in this poll, in case the caller polls only once.
        if self
            .sender
            .lock()
            .unwrap()
            .available
            .as_ref()
            .is_some_and(Sender::is_woken)
        {
            self.push(cx, Side::Read);
            if let Poll::Ready(result) = fill(cx) {
                return Poll::Ready(result);
            }
        }
        // The peer cannot answer what never reached it. Input that did
        // arrive comes first, since a peer may answer and leave.
        ready!(self.sending(cx)).sender.as_mut().unwrap().check()?;
        Poll::Pending
    }

    fn poll_parts(
        complete: &steps::Complete<Arc<Self>>,
        cx: &mut Context<'_>,
        parts: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let shared = complete.shared();
        let Poll::Ready(ref mut loan) = shared.sending(cx) else {
            return Poll::Pending;
        };
        let mut batch = Batch {
            shared,
            sender: loan.sender.as_mut().unwrap(),
            cx,
            side: Side::Write,
        };
        match output::write(complete, &mut batch, parts) {
            Some(result) => Poll::Ready(result),
            None => Poll::Pending,
        }
    }

    fn poll_shutdown(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        {
            let mut session = self.session.lock().unwrap();
            let Session { closed, conn, .. } = &mut *session;
            steps::begin_close(closed, conn);
        }
        self.poll_flush(cx, Side::Write)
    }

    fn poll_close(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_shutdown(cx))?;
        let mut loan = ready!(self.sending(cx));
        let sender = loan.sender.as_mut().unwrap();
        // The read half may have queued something in the meantime.
        ready!(self.poll_records(sender, cx, Side::Write));
        sender.poll_close(cx, Side::Write)
    }
}

/// Complete the handshake of a fresh connection.
pub(crate) async fn handshake<S: Transport>(
    receiver: Receiver<S::Reader>,
    sender: Sender<S::Writer>,
    conn: Connection,
) -> io::Result<TlsStream<S>> {
    let mut shared = Arc::new(Shared {
        sender: Mutex::new(SendSlot::new(sender)),
        session: Mutex::new(Session {
            conn,
            failure: None,
            closed: false,
        }),
    });
    let mut read = TlsReadHalf::<S> {
        receiver,
        meter: meter::Meter::default(),
        deferred: None,
        shared: shared.clone(),
    };
    let complete = loop {
        let flight = steps::flight(shared, |shared| {
            let session = shared.session.lock().unwrap();
            let handshaking = session.conn.is_handshaking();
            let server = matches!(session.conn, Connection::Server(_));
            let version = session.conn.protocol_version();
            let tickets = server && version == Some(ProtocolVersion::TLSv1_3);
            (handshaking, tickets, session.failure.is_some())
        });
        let next = match flight {
            steps::Flight::Tickets(complete) => {
                // The client may never read the tickets.
                read.push().await;
                break complete;
            }
            steps::Flight::Flush(next) => next,
        };
        // This also sends an alert queued by a failure.
        let sent = next.shared().flush().await;
        next.shared().failure()?;
        match steps::resume(next, sent) {
            Ok(steps::Resume::Done(complete)) => break complete,
            Ok(steps::Resume::Read(handle)) => shared = handle,
            Err(error) => {
                // The peer may have explained why it closed the connection.
                while let Ok(1..) = read.process().await {
                    read.shared.failure()?;
                }
                read.shared.failure()?;
                return Err(error);
            }
        }
        if read.process().await? == 0 {
            shared.failure()?;
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "peer closed the connection during the TLS handshake",
            ));
        }
    };
    #[cfg(ritsu_tls_idle)]
    {
        read.receiver.resize(true);
        let mut slot = complete.shared().sender.lock().unwrap();
        if let Some(sender) = &mut slot.available {
            if sender.buffer.is_empty() {
                sender.buffer = Vec::new();
            }
        }
    }
    let facts = Facts::new(&complete.shared().session.lock().unwrap().conn);
    Ok(TlsStream {
        read,
        write: TlsWriteHalf { complete },
        facts,
    })
}

impl<S: Transport> TlsReadHalf<S> {
    /// Feed one batch of ciphertext to rustls. Zero means EOF. Pending records
    /// are sent while waiting. If that fails, so does the wait.
    async fn process(&mut self) -> io::Result<usize> {
        let Self {
            receiver, shared, ..
        } = self;
        {
            let mut fill = pin!(receiver.fill());
            poll_fn(|cx| shared.poll_input(cx, |cx| fill.as_mut().poll(cx))).await?;
        }
        Ok(self.feed())
    }

    /// Give the received ciphertext to rustls and return its length.
    fn feed(&mut self) -> usize {
        let Self {
            receiver,
            meter,
            shared,
            ..
        } = self;
        let (count, failed) = {
            let mut session = shared.session.lock().unwrap();
            session.feed(meter, receiver.input())
        };
        receiver.consume(count);
        send_slot::report(&mut Gate::new(&shared.sender), failed);
        count
    }

    async fn push(&mut self) {
        poll_fn(|cx| {
            self.shared.push(cx, Side::Read);
            Poll::Ready(())
        })
        .await
    }

    /// As [`TlsStream::read`].
    pub async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        self.read_plaintext(|session| session.take(dst)).await
    }

    /// Repeat this until it returns plaintext, an end or a failure.
    async fn read_plaintext(
        &mut self,
        mut take: impl FnMut(&mut Session) -> Option<io::Result<usize>>,
    ) -> io::Result<usize> {
        loop {
            if self.meter.rest() {
                ritsu::coop::yield_now().await;
            }
            ritsu::coop::checkpoint().await;
            // This also makes a best effort to send the alert for a failure.
            self.push().await;
            if let Some(result) = take(&mut self.shared.session.lock().unwrap()) {
                return result;
            }
            if let Some(error) = self.deferred.take() {
                return Err(error);
            }
            self.process().await?;
        }
    }

    /// As [`TlsStream::read_exact`].
    pub async fn read_exact(&mut self, dst: &mut [u8]) -> io::Result<()> {
        Transfer::new(dst).read_exact(self).await
    }

    /// As [`TlsStream::get_ref`].
    pub fn get_ref(&self) -> &S::Reader {
        self.receiver.get_ref()
    }
}

impl<S: Transport> TlsWriteHalf<S> {
    /// As [`TlsStream::write`].
    pub async fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        self.write_parts(&[io::IoSlice::new(src)]).await
    }

    async fn write_parts(&mut self, parts: &[io::IoSlice<'_>]) -> io::Result<usize> {
        if parts.iter().all(|part| part.is_empty()) {
            return Ok(0);
        }
        ritsu::coop::checkpoint().await;
        poll_fn(|cx| Shared::poll_parts(&self.complete, cx, parts)).await
    }

    /// As [`TlsStream::write_all`].
    pub async fn write_all(&mut self, src: &[u8]) -> io::Result<()> {
        Transfer::new(src).write_all(self).await
    }

    /// As [`TlsStream::flush`].
    pub async fn flush(&mut self) -> io::Result<()> {
        self.complete.shared().flush().await
    }

    /// As [`TlsStream::shutdown`].
    pub async fn shutdown(&mut self) -> io::Result<()> {
        poll_fn(|cx| self.complete.shared().poll_shutdown(cx)).await
    }

    /// As [`TlsStream::close_write`].
    pub async fn close_write(&mut self) -> io::Result<()> {
        poll_fn(|cx| self.complete.shared().poll_close(cx)).await
    }
}

impl<S: Transport> TlsStream<S> {
    /// Read decrypted bytes. Zero on a nonempty buffer means that the peer
    /// sent `close_notify`. A connection that ends without it is reported as
    /// `UnexpectedEof`, since an attacker may have truncated it. A protocol
    /// error is reported as `InvalidData` after all earlier plaintext.
    ///
    /// Pending records are sent meanwhile. If that fails, everything that has
    /// already arrived is returned first, because a peer may answer and leave.
    /// Then the read fails instead of waiting for an answer.
    ///
    /// Dropping the future loses no plaintext.
    pub async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        self.read.read(dst).await
    }

    /// Encrypt a prefix of `src` and return its length. This waits only for
    /// records of earlier calls. See [`TlsStream`] for when records are sent.
    /// Any failure to send, now or earlier, is permanent and returned here.
    ///
    /// Dropping the future before it completes accepts no bytes.
    pub async fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        self.write.write(src).await
    }

    /// Wait until the inner stream has taken every pending record, and flush
    /// it as well.
    ///
    /// Dropping the future keeps the rest pending. Call it again to resume.
    pub async fn flush(&mut self) -> io::Result<()> {
        self.write.flush().await
    }

    /// Send `close_notify` after all pending records. Later writes fail with
    /// `BrokenPipe`. The peer may continue to send, so reads still work. The
    /// inner stream stays open until this value is dropped.
    ///
    /// Writing ends even if the future is dropped. Call it again to resume.
    ///
    /// Read until the end before dropping the stream. A TCP socket that is
    /// closed with unread input, which includes TLS 1.3 session tickets, resets
    /// the connection, and the peer may lose the end of the data.
    ///
    /// With debug assertions, rustls 0.23 panics if a later read receives an
    /// invalid record, because it asserts that no alert follows `close_notify`.
    /// Release builds return `InvalidData`.
    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.write.shutdown().await
    }

    /// As [`shutdown`](Self::shutdown), then close the inner writer too. An
    /// inner stream without that ability stays open.
    pub async fn close_write(&mut self) -> io::Result<()> {
        self.write.close_write().await
    }

    /// Fill the slice or report early EOF. Use `Transfer` to keep progress
    /// across cancellation.
    pub async fn read_exact(&mut self, dst: &mut [u8]) -> io::Result<()> {
        self.read.read_exact(dst).await
    }

    /// Write the whole slice without a final flush. Cancellation may leave an
    /// accepted prefix. `Transfer` retains its exact length.
    pub async fn write_all(&mut self, src: &[u8]) -> io::Result<()> {
        self.write.write_all(src).await
    }

    /// Borrow the halves, to read and write concurrently in one task.
    pub fn split(&mut self) -> (&mut TlsReadHalf<S>, &mut TlsWriteHalf<S>) {
        (&mut self.read, &mut self.write)
    }

    /// Separate the halves, to read and write in different tasks. Look up the
    /// results of the handshake first.
    pub fn into_split(self) -> (TlsReadHalf<S>, TlsWriteHalf<S>) {
        (self.read, self.write)
    }

    /// The application protocol selected by ALPN, if both sides offered one.
    /// Set the offers in `alpn_protocols` of either configuration.
    pub fn alpn_protocol(&self) -> Option<&[u8]> {
        self.facts.alpn.as_deref()
    }

    /// The peer's certificate chain, starting with its own certificate. A
    /// server only has one if its configuration requests client certificates.
    pub fn peer_certificates(&self) -> Option<&[CertificateDer<'static>]> {
        self.facts.certificates.as_deref()
    }

    /// The host name that a client requested by SNI. Always `None` on the
    /// client side.
    pub fn server_name(&self) -> Option<&str> {
        self.facts.server_name.as_deref()
    }

    /// The negotiated TLS version.
    pub fn protocol_version(&self) -> Option<ProtocolVersion> {
        self.facts.version
    }

    /// Whether the handshake was full or resumed an earlier session.
    ///
    /// Connections resume if they share a configuration, since it holds the
    /// session cache. With TLS 1.3 the client learns its tickets from reads
    /// after the handshake.
    pub fn handshake_kind(&self) -> Option<HandshakeKind> {
        self.facts.kind
    }

    /// Give up TLS and return the directions of the inner stream, for example to
    /// [reunite](ritsu::io::OwnedReadHalf::reunite) a socket. Returns the stream
    /// unchanged while an operation is in progress, never right after a completed
    /// flush, shutdown or `close_write`.
    ///
    /// Data the peer sent after its `close_notify` may be lost, since reads run
    /// ahead. Read until `Ok(0)` before, or a connection cut by an attacker looks
    /// like a complete one.
    pub fn into_inner(self) -> Result<(S::Reader, S::Writer), Box<Self>> {
        if !self
            .write
            .complete
            .shared()
            .sender
            .lock()
            .unwrap()
            .extractable()
        {
            return Err(Box::new(self));
        }
        let Self { read, write, facts } = self;
        let TlsReadHalf {
            receiver, shared, ..
        } = read;
        drop(shared);
        let writer = Arc::into_inner(write.complete.into_shared())
            .and_then(|shared| shared.sender.into_inner().unwrap().extract().into_inner());
        drop(facts);
        let writer = writer.expect("an idle sender owned by its two halves");
        Ok((receiver.into_inner(), writer))
    }

    /// The reader of the inner stream. For Ritsu's sockets, `as_ref` on it
    /// gives the socket with its addresses and options.
    pub fn get_ref(&self) -> &S::Reader {
        self.read.get_ref()
    }
}

impl<S: Transport> fmt::Debug for TlsStream<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shared = self.write.complete.shared();
        let mut output = f.debug_struct("TlsStream");
        output
            .field("protocol", &self.facts.version)
            .field("unprocessed_input", &self.read.receiver.input().len());
        // Another half may be running. Do not wait for it.
        if let Ok(slot) = shared.sender.try_lock() {
            if let Some(sender) = &slot.available {
                output
                    .field("sending", &!sender.is_idle())
                    .field("send_failed", &sender.failed());
            }
        }
        if let Ok(session) = shared.session.try_lock() {
            output
                .field("queued_records", &session.conn.wants_write())
                .field("failure", &session.failure)
                .field("closed", &session.closed);
        }
        output.finish_non_exhaustive()
    }
}
impl<S: Transport> fmt::Debug for TlsReadHalf<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsReadHalf(..)")
    }
}
impl<S: Transport> fmt::Debug for TlsWriteHalf<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsWriteHalf(..)")
    }
}

/// TLS inside TLS, for example through an https proxy.
impl<S: Transport> Transport for TlsStream<S> {
    type Reader = TlsReadHalf<S>;
    type Writer = TlsWriteHalf<S>;

    fn into_halves(self) -> (Self::Reader, Self::Writer) {
        self.into_split()
    }
}

impl<S: Transport> AsyncRead for TlsStream<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        Self::read(self, dst).await
    }
    async fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> io::Result<usize> {
        self.read.read_append(dst, limit).await
    }
}
impl<S: Transport> AsyncRead for TlsReadHalf<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        Self::read(self, dst).await
    }
    async fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> io::Result<usize> {
        if limit == 0 {
            return Ok(0);
        }
        self.read_plaintext(|session| {
            let read = |space: &mut [u8]| {
                let blocked = || Err(io::ErrorKind::WouldBlock.into());
                session.take(space).unwrap_or_else(blocked)
            };
            match append_from(dst, limit, read) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
                result => Some(result),
            }
        })
        .await
    }
}
impl<S: Transport> AsyncWrite for TlsStream<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        Self::write(self, src).await
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [io::IoSlice<'a>]) -> io::Result<usize> {
        self.write.write_parts(parts).await
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    async fn flush(&mut self) -> io::Result<()> {
        Self::flush(self).await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        Self::close_write(self).await
    }
}
impl<S: Transport> AsyncWrite for TlsWriteHalf<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        Self::write(self, src).await
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [io::IoSlice<'a>]) -> io::Result<usize> {
        self.write_parts(parts).await
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    async fn flush(&mut self) -> io::Result<()> {
        Self::flush(self).await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        Self::close_write(self).await
    }
}

#[cfg(test)]
#[cfg(any(feature = "aws-lc-rs", feature = "ring"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::task::Wake;

    struct Writer;
    impl AsyncWrite for Writer {
        async fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            ritsu::coop::yield_now().await;
            Ok(1)
        }
    }
    struct Check(Arc<Shared<Writer>>, AtomicUsize);
    impl Wake for Check {
        fn wake(self: Arc<Self>) {
            assert!(
                self.0.sender.try_lock().is_ok(),
                "sender locked during wake"
            );
            if self.1.fetch_add(1, Relaxed) == 0 {
                let waker = Waker::from(self.clone());
                self.0.push(&mut Context::from_waker(&waker), Side::Read);
                assert_eq!(self.1.load(Relaxed), 1);
            }
        }
    }

    fn shared<W: AsyncWrite + 'static>(writer: W) -> Arc<Shared<W>> {
        let config = crate::client_config(rustls::RootCertStore::empty()).unwrap();
        let client =
            rustls::ClientConnection::new(Arc::new(config), "localhost".try_into().unwrap())
                .unwrap();
        Arc::new(Shared {
            sender: Mutex::new(SendSlot::new(Sender::new(writer))),
            session: Mutex::new(Session {
                conn: client.into(),
                failure: None,
                closed: false,
            }),
        })
    }

    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Relaxed);
        }
    }

    struct Blocked;
    impl AsyncWrite for Blocked {
        async fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            std::future::pending().await
        }
    }

    #[test]
    fn return_wakes_only_the_latest_poll_and_forwards_failure() {
        let shared = shared(Blocked);
        let writer = Arc::new(Count::default());
        let write = Waker::from(writer.clone());
        let mut cx = Context::from_waker(&write);
        assert!(shared.poll_flush(&mut cx, Side::Write).is_pending());
        let Poll::Ready(loan) = shared.sending(&cx) else {
            panic!()
        };
        let cancelled = Arc::new(Count::default());
        let current = Arc::new(Count::default());
        for reader in [&cancelled, &current] {
            let waker = Waker::from(reader.clone());
            shared.push(&mut Context::from_waker(&waker), Side::Read);
        }
        assert_eq!(Arc::strong_count(&cancelled), 1);
        send_slot::report(&mut Gate::new(&shared.sender), true);
        assert_eq!(writer.0.load(Relaxed), 0);
        assert_eq!(current.0.load(Relaxed), 0);
        drop(loan);
        assert_eq!(writer.0.load(Relaxed), 1);
        assert_eq!(current.0.load(Relaxed), 1);
        assert_eq!(cancelled.0.load(Relaxed), 0);
        assert!(!shared.sender.try_lock().unwrap().notify);
    }

    #[test]
    fn blocked_halves_do_not_keep_waking_each_other() {
        let shared = shared(Blocked);
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        // The reader contends twice in one poll, then services the return wake.
        let Poll::Ready(mut loan) = shared.sending(&cx) else {
            panic!()
        };
        assert!(shared.poll_input(&mut cx, |_| Poll::Pending).is_pending());
        assert!(shared
            .poll_records(loan.sender.as_mut().unwrap(), &mut cx, Side::Write)
            .is_pending());
        assert_eq!(count.0.load(Relaxed), 0);
        drop(loan);
        assert_eq!(count.0.load(Relaxed), 1);
        for _ in 0..8 {
            assert!(shared.poll_input(&mut cx, |_| Poll::Pending).is_pending());
            assert!(shared.poll_flush(&mut cx, Side::Write).is_pending());
        }
        assert_eq!(count.0.load(Relaxed), 1);
    }

    #[test]
    fn a_panicking_writer_releases_the_reader_and_is_never_polled_again() {
        struct Panics;
        impl AsyncWrite for Panics {
            async fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                let mut first = true;
                poll_fn(|_| {
                    if std::mem::take(&mut first) {
                        Poll::Pending
                    } else {
                        panic!("inner writer");
                    }
                })
                .await
            }
        }
        let shared = shared(Panics);
        let reader = Arc::new(Count::default());
        let waker = Waker::from(reader.clone());
        shared.push(&mut Context::from_waker(&waker), Side::Read);
        let mut cx = Context::from_waker(Waker::noop());
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            shared.poll_flush(&mut cx, Side::Write)
        }));
        assert!(panic.is_err());
        assert!(shared.sender.try_lock().unwrap().available.is_some());
        for side in [Side::Read, Side::Write] {
            assert!(matches!(
                shared.poll_flush(&mut cx, side),
                Poll::Ready(Err(_))
            ));
        }
        assert_eq!(reader.0.load(Relaxed), 1);
    }

    #[test]
    fn a_synchronous_transport_wake_can_reenter_the_other_half() {
        let shared = shared(Writer);
        let check = Arc::new(Check(shared.clone(), AtomicUsize::new(0)));
        let waker = Waker::from(check.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(shared.poll_flush(&mut cx, Side::Write).is_pending());
        assert_eq!(check.1.load(Relaxed), 2, "reader missed sender return");
    }
}
