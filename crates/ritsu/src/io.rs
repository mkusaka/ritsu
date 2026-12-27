//! Sockets, timers and the traits for byte streams.
//!
//! | Use | For |
//! | --- | --- |
//! | [`Listener`], [`Stream`] | TCP |
//! | [`Datagram`] | UDP |
//! | `UnixListener`, `UnixStream`, `UnixDatagram` | Local sockets on Unix |
//! | `SocketBuilder` | Options that must be set before binding, on Linux and macOS |
//! | [`sleep`], [`timeout`], [`Interval`] | Time. The same items are in [`crate::time`] |
//! | [`AsyncRead`], [`AsyncWrite`], [`BufReader`] | Code that works with any stream |
//! | [`Transfer`], [`CopyState`] | Transfers that continue after a cancellation |
//! | [`Async`] | Another nonblocking descriptor |
//!
//! Everything here works with any executor and needs no setup. Sockets and timers
//! may move between threads and runtimes.
//!
//! # Cancellation
//!
//! Dropping the future of one read, write, accept or receive loses nothing. Either
//! it has not happened, or its future had already returned. Calls that take several
//! steps, such as `read_exact` and `write_all`, can stop in the middle. Use
//! [`Transfer`] to keep their progress.
#[cfg(target_os = "macos")]
#[path = "io/kqueue.rs"]
mod driver;
#[cfg(target_os = "linux")]
#[path = "io/linux.rs"]
mod driver;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[path = "io/fallback.rs"]
mod driver;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod parker;
mod polling;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod readiness;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod worker;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[path = "io/thread_only.rs"]
pub(crate) mod worker;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use driver::shutdown_idle_reactor;
#[cfg(target_os = "macos")]
pub(crate) use driver::Alert;
pub use driver::Async;
pub use polling::{PollRead, PollState, PollWrite};
mod interval;
mod time;
pub use interval::{Interval, MissedTick};
use std::{
    future::Future,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    task::Poll,
    time::Duration,
};
pub use time::{now, shutdown_idle_timer, Timer};

/// Which thread waits for socket readiness.
///
/// Select it with [`RuntimeBuilder::io_driver`](crate::runtime::RuntimeBuilder::io_driver)
/// or [`LocalExecutor::with_io_driver`](crate::LocalExecutor::with_io_driver).
/// The choice does not affect which sockets and timers can be used where.
///
/// The default, [`Worker`](Self::Worker), is that of a
/// [`Runtime`](crate::Runtime). A plain
/// [`LocalExecutor::new`](crate::LocalExecutor::new) uses the reactor thread.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IoDriver {
    /// One reactor thread for the whole process, and one for timers. They
    /// wake the thread that runs the task.
    ReactorThread,
    /// Each executor thread waits for the sockets and timers of its own tasks
    /// while it has nothing to run. This saves a thread switch per event.
    ///
    /// A socket belongs to the thread that creates it and follows its task to
    /// another thread once. Used from more threads, it falls back to the
    /// reactor thread. A timer belongs to the thread that polled it last. A
    /// task that blocks its thread delays events and timers that others expect
    /// from that thread by about 20 ms.
    ///
    /// Each thread opens three descriptors on Linux and one on macOS. The
    /// reactor thread also runs, to help a thread that is stuck. It does not
    /// wake up while all others are idle.
    ///
    /// Linux and macOS only. A thread that cannot create its queue, and every
    /// thread on other targets, uses the reactor thread.
    #[default]
    Worker,
}
#[cfg(feature = "test-clock")]
pub use time::{AutoAdvanceHold, TestClock};

/// Wait for a duration, measured from the first poll. A duration too large to
/// represent never ends. Dropping the future removes the timer.
///
/// Use [`Interval`] for regular work, since repeated sleeps drift by the time that
/// the work takes.
///
/// # Panics
/// The future panics like [`Timer`] if no timer thread can be started.
///
/// ```
/// use ritsu::{io::sleep, LocalExecutor};
/// use std::time::{Duration, Instant};
///
/// let start = Instant::now();
/// LocalExecutor::new().run_until(sleep(Duration::from_millis(5)));
/// assert!(start.elapsed() >= Duration::from_millis(5));
/// ```
pub async fn sleep(duration: Duration) {
    let timer = Timer::after(duration);
    // A zero sleep never waits, so a loop of them would starve other tasks.
    crate::coop::checkpoint().await;
    timer.await;
}

/// The time limit passed before the operation finished. See [timeout].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

impl std::fmt::Display for Elapsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the deadline elapsed")
    }
}
impl std::error::Error for Elapsed {}

/// Limit the time of an operation. Fails with [`Elapsed`] when the time is up and
/// drops the operation before it returns.
///
/// The time counts from the first poll. The operation is polled first, so it wins
/// if both are ready, and it gets one poll even with a limit of zero.
///
/// What a drop means depends on the operation. Bytes that were written stay
/// written, and a blocking job that has started runs on. An operation that never
/// returns from a poll cannot be stopped.
///
/// # Panics
/// The future panics if it is polled after it completed, or like [`Timer`] if no
/// timer thread can be started.
///
/// ```
/// use ritsu::{io::{timeout, Elapsed}, LocalExecutor};
/// use std::time::Duration;
///
/// LocalExecutor::new().run_until(async {
///     let limit = Duration::from_millis(5);
///     assert_eq!(timeout(limit, async { 7 }).await, Ok(7));
///     assert_eq!(timeout(limit, std::future::pending::<()>()).await, Err(Elapsed));
/// });
/// ```
pub fn timeout<F: Future>(
    duration: Duration,
    future: F,
) -> impl Future<Output = Result<F::Output, Elapsed>> {
    Limited {
        limit: Limit::After(duration),
        operation: Some(future),
    }
}

pin_project_lite::pin_project! {
    // An async function that takes a future by value stores it twice, which
    // would double the size of the enclosing futures at every level.
    struct Limited<F> {
        // Dropped before the operation, like the operation itself as soon as
        // there is a result.
        limit: Limit,
        #[pin]
        operation: Option<F>,
    }
}

/// The timer starts with the first poll and uses the clock current then.
enum Limit {
    After(Duration),
    At(Option<std::time::Instant>),
    Running(Timer),
}

impl Limit {
    fn timer(&mut self) -> &mut Timer {
        let timer = match self {
            Self::Running(timer) => return timer,
            Self::After(duration) => Timer::after(*duration),
            Self::At(deadline) => deadline.map_or_else(Timer::never, Timer::at),
        };
        *self = Self::Running(timer);
        self.timer()
    }
}

impl<F: Future> Future for Limited<F> {
    type Output = Result<F::Output, Elapsed>;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();
        let operation = this.operation.as_mut().as_pin_mut();
        let operation = operation.expect("polled after completion");
        let result = std::task::ready!(poll_race(operation, this.limit.timer(), cx));
        *this.limit = Limit::At(None);
        this.operation.set(None);
        Poll::Ready(result)
    }
}

include!("io/race_steps.rs");
macro_rules! race_item {
    ($item:item) => {
        $item
    };
}
race_steps!(race_item);

fn poll_race<F: Future>(
    operation: std::pin::Pin<&mut F>,
    timer: &mut Timer,
    cx: &mut std::task::Context<'_>,
) -> Poll<Result<F::Output, Elapsed>> {
    let value = match operation.poll(cx) {
        Poll::Ready(v) => Some(v),
        Poll::Pending => None,
    };
    let expired = value.is_none() && std::pin::Pin::new(timer).poll(cx).is_ready();
    match resolve(value, expired, Elapsed) {
        Some(v) => Poll::Ready(v),
        None => Poll::Pending,
    }
}

/// Like [`timeout`] with a point in time, so that several operations can share one
/// limit. With `None` there is no limit.
pub fn timeout_at<F: Future>(
    deadline: impl Into<Option<std::time::Instant>>,
    future: F,
) -> impl Future<Output = Result<F::Output, Elapsed>> {
    Limited {
        limit: Limit::At(deadline.into()),
        operation: Some(future),
    }
}

include!("io/connect_steps.rs");
connect_steps!(race_item);

fn attempt_deadline(duration: Duration) -> io::Result<std::time::Instant> {
    if duration.is_zero() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    now()
        .checked_add(duration)
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

/// A TCP socket that accepts connections. Dropping it closes the socket.
/// Connections that were not accepted yet are then reset.
///
/// ```
/// use ritsu::{future::try_join, io::{Listener, Stream}, LocalExecutor};
///
/// LocalExecutor::new().run_until(async {
///     // Port 0 lets the system choose.
///     let listener = Listener::bind(([127, 0, 0, 1], 0).into())?;
///     let address = listener.local_addr()?;
///     let server = async {
///         let (mut stream, _peer) = listener.accept().await?;
///         let mut request = [0; 4];
///         stream.read_exact(&mut request).await?;
///         assert_eq!(&request, b"ping");
///         stream.write_all(b"pong").await
///     };
///     let client = async {
///         let mut stream = Stream::connect(address).await?;
///         stream.write_all(b"ping").await?;
///         let mut answer = [0; 4];
///         stream.read_exact(&mut answer).await?;
///         Ok(answer)
///     };
///     let ((), answer) = try_join(server, client).await?;
///     assert_eq!(&answer, b"pong");
///     std::io::Result::Ok(())
/// })?;
/// # std::io::Result::Ok(())
/// ```
#[derive(Debug)]
pub struct Listener(Async<TcpListener>);
/// A TCP connection. Dropping it closes the socket in the background. If received
/// bytes are still unread, the peer can lose data that was sent before. Use
/// [`close_gracefully`](Self::close_gracefully) to avoid that.
///
/// Reading and writing borrow the whole stream. To do both at once, use
/// [`split`](Self::split) in one task or [`into_split`](Self::into_split) for two.
///
/// This is not the trait for asynchronous sequences,
/// [`stream::Stream`](crate::stream::Stream).
#[derive(Debug)]
pub struct Stream(Async<TcpStream>);
impl Listener {
    /// Bind to an address and start to listen. Does not wait. Port 0 lets the
    /// system choose, see [`local_addr`](Self::local_addr).
    ///
    /// This uses the settings of [`std::net::TcpListener::bind`]. `SocketBuilder`
    /// offers others, such as a longer queue of waiting connections.
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Async::<TcpListener>::bind(addr).map(Self)
    }
    /// The address that the socket is bound to, with its real port.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }
    /// Wait for a connection and return it with the address of the peer. Dropping
    /// the future loses no connection.
    ///
    /// An error usually concerns one connection or a lack of descriptors, not the
    /// listener. A server should continue, after a short pause if descriptors ran
    /// out, since the waiting connection makes the next call fail at once.
    pub async fn accept(&self) -> io::Result<(Stream, SocketAddr)> {
        let (stream, addr) = self.0.accept().await?;
        Ok((Stream(stream), addr))
    }
}
async fn connect_ordered<T, F: Future<Output = io::Result<T>>>(
    addresses: &[SocketAddr],
    per_attempt: Duration,
    mut open: impl FnMut(SocketAddr) -> F,
) -> io::Result<T> {
    if addresses.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut index = 0;
    loop {
        let address = addresses[index];
        crate::coop::checkpoint().await;
        let limit = attempt_deadline(per_attempt)?;
        let attempt = timeout_at(limit, open(address))
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
        if let Some(result) = finish_attempt(&mut index, addresses.len(), attempt) {
            return result;
        }
    }
}

impl Stream {
    /// Try addresses in order with a fresh timeout for each connection.
    /// Return the first success or the final error. The list must not be
    /// empty. Dropping this future closes the current socket and prevents
    /// later attempts, but a peer may already have observed a connection.
    pub async fn connect_any(addresses: &[SocketAddr], per_attempt: Duration) -> io::Result<Self> {
        connect_ordered(addresses, per_attempt, Self::connect).await
    }

    /// Resolve on the supplied blocking pool, for example
    /// [`FileSystem::shared`](crate::fs::FileSystem::shared), and try the addresses
    /// in order. The per-attempt duration excludes name resolution. Wrap
    /// the whole call in [timeout] to also bound the wait for DNS.
    ///
    /// ```no_run
    /// use ritsu::{fs::FileSystem, io::Stream, LocalExecutor};
    /// use std::time::Duration;
    ///
    /// let fs = FileSystem::shared();
    /// let each = Duration::from_secs(5);
    /// let stream = LocalExecutor::new()
    ///     .run_until(Stream::connect_host(fs, "example.com", 80, each))?;
    /// println!("connected to {}", stream.peer_addr()?);
    /// # std::io::Result::Ok(())
    /// ```
    pub async fn connect_host(
        resolver: &crate::fs::FileSystem,
        host: impl Into<String>,
        port: u16,
        per_attempt: Duration,
    ) -> io::Result<Self> {
        attempt_deadline(per_attempt)?;
        let addresses = resolver.resolve(host, port).await?;
        if addresses.is_empty() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        Self::connect_any(&addresses, per_attempt).await
    }
    /// Connect to an address. The system decides how long it tries, often more than
    /// a minute, so wrap this in [`timeout`]. Dropping the future closes the socket,
    /// but the peer may already have seen the connection.
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        Async::<TcpStream>::connect(addr).await.map(Self)
    }
    /// Wait for bytes and read as many as are there and fit. Zero means that the
    /// peer has ended its side, unless `buf` is empty. Dropping the future loses no
    /// bytes.
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_with(|mut socket| socket.read(buf)).await
    }
}

/// A UDP socket. Each call sends or receives one packet. Packets can be lost,
/// repeated and reordered on the way.
///
/// All methods take `&self`, so tasks can share the socket. Each packet reaches one
/// of the tasks that receive.
///
/// ```
/// use ritsu::{io::Datagram, LocalExecutor};
///
/// LocalExecutor::new().run_until(async {
///     let server = Datagram::bind(([127, 0, 0, 1], 0).into())?;
///     let client = Datagram::bind(([127, 0, 0, 1], 0).into())?;
///     client.send_to(b"hello", server.local_addr()?).await?;
///
///     let mut buffer = [0; 1500];
///     let (size, from) = server.recv_from(&mut buffer).await?;
///     assert_eq!(&buffer[..size], b"hello");
///     assert_eq!(from, client.local_addr()?);
///     std::io::Result::Ok(())
/// })?;
/// # std::io::Result::Ok(())
/// ```
#[derive(Debug)]
pub struct Datagram(Async<std::net::UdpSocket>);
impl Datagram {
    /// Bind to an address. Does not wait. Port 0 lets the system choose.
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Async::new(std::net::UdpSocket::bind(addr)?).map(Self)
    }
    /// The address that the socket is bound to, with its real port.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }

    /// Wait for a packet and return its size and sender. A packet can be empty. If
    /// the buffer is too small, the rest of the packet is lost, and Windows reports
    /// an error. Dropping the future loses no packet.
    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.0.read_with(|s| s.recv_from(buf)).await
    }
    /// Send one packet, after waiting for room in the send buffer. Success does not
    /// mean that it arrives. Dropping the future while it waits sends nothing.
    pub async fn send_to(&self, buf: &[u8], addr: SocketAddr) -> io::Result<usize> {
        self.0.write_with(|s| s.send_to(buf, addr)).await
    }
}

/// A local stream connection, by path or as a [`pair`](Self::pair). It behaves like
/// [`Stream`].
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixStream(Async<std::os::unix::net::UnixStream>);
#[cfg(unix)]
impl UnixStream {
    /// Create two connected streams without a path, for example to talk to a child
    /// process.
    pub fn pair() -> io::Result<(Self, Self)> {
        let (a, b) = std::os::unix::net::UnixStream::pair()?;
        Ok((Self(Async::new(a)?), Self(Async::new(b)?)))
    }
    /// Connect to the listener at a path. Dropping the future closes the socket.
    ///
    /// **This does not wait if the queue of the listener is full.** Linux then fails
    /// with WouldBlock, and macOS with ConnectionRefused as if nobody listened. Try
    /// again after a pause.
    pub async fn connect(path: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Async::<std::os::unix::net::UnixStream>::connect(path)
            .await
            .map(Self)
    }
    /// Like [`Stream::read`].
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_with(|mut socket| socket.read(buf)).await
    }
    /// Like [`Stream::write`].
    pub async fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_with(|mut socket| socket.write(buf)).await
    }
}

/// Accepts local stream connections at a path. Dropping it closes the socket but
/// leaves the path, and a later bind to the same path fails until it is removed.
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixListener(Async<std::os::unix::net::UnixListener>);
#[cfg(unix)]
impl UnixListener {
    /// Create the path and start to listen. Does not wait. Fails with AddrInUse if
    /// the path exists, also if no listener uses it any more. Remove it yourself.
    pub fn bind(path: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Async::new(std::os::unix::net::UnixListener::bind(path)?).map(Self)
    }
    /// Wait for a connection. Dropping the future loses no connection. For errors
    /// see [`Listener::accept`].
    pub async fn accept(&self) -> io::Result<UnixStream> {
        self.0.accept().await.map(|(stream, _)| UnixStream(stream))
    }
}

mod net;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod socket_builder;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use socket_builder::SocketBuilder;
#[cfg(unix)]
mod unix_datagram;
#[cfg(unix)]
pub use unix_datagram::UnixDatagram;
mod split;
pub use split::{OwnedReadHalf, OwnedWriteHalf, ReadHalf, ReuniteError, WriteHalf};
mod transfer;
pub use transfer::{append_some, read_some, CopyState, Transfer};
mod buffered;
pub use buffered::{AsyncBufRead, BufReader};
mod append;
pub use append::append_from;
mod buffers;
pub use buffers::{BufferPool, OwnedBuffer};

/// A source of bytes. Sockets, files, pipes and wrappers around them implement it.
///
/// ```
/// use ritsu::{channel::pipe, io::{AsyncRead, AsyncWrite}, LocalExecutor};
///
/// /// Works with TCP, TLS, a pipe or a file.
/// async fn count(mut source: impl AsyncRead) -> std::io::Result<usize> {
///     let (mut total, mut buffer) = (0, [0; 1024]);
///     loop {
///         match source.read(&mut buffer).await? {
///             0 => return Ok(total),
///             n => total += n,
///         }
///     }
/// }
///
/// let (reader, mut writer) = pipe::pipe(16);
/// let total = LocalExecutor::new().run_until(async {
///     writer.write_all(b"hello").await?;
///     writer.close_write().await?;
///     count(reader).await
/// })?;
/// assert_eq!(total, 5);
/// # std::io::Result::Ok(())
/// ```
///
/// # Cancellation
///
/// Dropping a pending [read](Self::read) must not lose bytes. The next read
/// returns everything the dropped one would have returned, so a caller can put
/// a read under a timeout or in a race. The destination's contents are
/// unspecified after a dropped read. An implementation that cannot keep this
/// promise in some case must document it. Combinators that call read more than
/// once, such as read_exact, keep earlier progress only in [Transfer] or
/// [CopyState].
pub trait AsyncRead: Send {
    /// Wait for bytes, read some and return their number, which can be less than the
    /// buffer holds. Zero means the end, unless the buffer is empty.
    fn read<'a>(
        &'a mut self,
        dst: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a;
    /// Append at most `limit` bytes to the vector and return their number. Zero
    /// means EOF, unless the limit is zero. Dropping the future leaves the
    /// vector as it was and loses no input that [read](Self::read) would keep.
    ///
    /// Sockets take memory only once input has arrived, and only for what has
    /// arrived. A connection that waits like this holds no buffer. The default
    /// extends the vector by the limit for the whole wait, which is correct for
    /// every reader. [append_from] helps to do better.
    fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        async move {
            let mut space = append::Space::new(dst, limit);
            let count = self.read(space.bytes()).await?;
            space.keep(count)
        }
    }
    /// Read into a pooled buffer and return it with the result. Dropping the
    /// future returns the buffer to its pool and loses no bytes.
    fn read_owned(
        &mut self,
        mut buffer: OwnedBuffer,
    ) -> impl Future<Output = (io::Result<usize>, OwnedBuffer)> + Send + '_ {
        async move {
            let n = self.read(&mut buffer).await;
            (n, buffer)
        }
    }
}
/// A destination of bytes. See [`AsyncRead`] for an example.
///
/// # Cancellation
///
/// Dropping a pending [write](Self::write) must have written nothing, so the
/// caller can retry the same bytes. An implementation may write a prefix or all
/// bytes of a dropped call only if its documentation says so. Generic code that
/// must support those writers cannot retry after cancellation. Combinators
/// that call write more than once, such as write_all, can leave a written
/// prefix. [Transfer] records its length.
pub trait AsyncWrite: Send {
    /// Wait for room and write some bytes from the front. Returns their number, which
    /// can be less than given. Use [`Transfer`] or an own `write_all` for all.
    fn write<'a>(
        &'a mut self,
        src: &'a [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a;
    /// Write a possibly partial prefix of several buffers, one after the other.
    /// Cancellation follows [write](Self::write). The default writes from the
    /// first buffer that is not empty, which is correct for every writer.
    fn write_vectored<'a>(
        &'a mut self,
        parts: &'a [io::IoSlice<'a>],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        let first = parts.iter().find(|part| !part.is_empty());
        self.write(first.map_or(&[], |part| part))
    }
    /// Whether [write_vectored](Self::write_vectored) takes more than one buffer
    /// at once. If not, it is better to copy small parts together. Wrappers must
    /// forward both methods.
    fn is_write_vectored(&self) -> bool {
        false
    }
    /// Write the first count bytes of a pooled buffer and return it with the
    /// result. Cancellation follows [write](Self::write) and returns the
    /// buffer to its pool.
    fn write_owned(
        &mut self,
        buffer: OwnedBuffer,
        count: usize,
    ) -> impl Future<Output = (io::Result<usize>, OwnedBuffer)> + Send + '_ {
        async move {
            let result = match buffer.get(..count) {
                Some(data) => self.write(data).await,
                None => Err(io::ErrorKind::InvalidInput.into()),
            };
            (result, buffer)
        }
    }

    /// Push bytes that earlier writes left in a userspace buffer towards the
    /// destination. The default does nothing, which is correct for writers
    /// without such a buffer. Wrappers must forward it. This gives no
    /// durability on files. After cancellation, call it again.
    fn flush(&mut self) -> impl Future<Output = io::Result<()>> + Send + '_ {
        async { Ok(()) }
    }

    /// Flush, then signal the end of the data. The reader sees EOF after it
    /// has consumed everything written before. The opposite direction stays
    /// open and later writes fail. This does not wait for the reader. After
    /// success another call has no effect. After cancellation, call it again.
    ///
    /// The default returns Unsupported, because silently ignoring the request
    /// could leave the reader waiting forever. Dropping the writer is the
    /// usual alternative. Wrappers must forward this method.
    fn close_write(&mut self) -> impl Future<Output = io::Result<()>> + Send + '_ {
        async { Err(io::ErrorKind::Unsupported.into()) }
    }
}

include!("io/close_steps.rs");
macro_rules! close_items {
    ($($item:item)*) => { $($item)* };
}
close_steps!(close_items);

async fn discard_tail(
    stream: &mut impl AsyncRead,
    limit: usize,
    end: std::time::Instant,
) -> io::Result<usize> {
    let mut left = limit;
    let mut scratch = [0; 1024];
    loop {
        crate::coop::checkpoint().await;
        // Continuously ready data must not starve expiration.
        if now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = stream.read(&mut scratch[..close_window(left)]).await?;
        match close_progress(&mut left, n) {
            None => return Err(io::ErrorKind::InvalidData.into()),
            Some(true) => return Ok(limit - left),
            Some(false) => {}
        }
    }
}

macro_rules! byte_stream {
    ($kind:ty) => {
        impl AsyncRead for $kind {
            async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
                Self::read(self, dst).await
            }
            async fn read_append<'a>(
                &'a mut self,
                dst: &'a mut Vec<u8>,
                limit: usize,
            ) -> io::Result<usize> {
                self.0
                    .read_with(|mut socket| append_from(dst, limit, |space| socket.read(space)))
                    .await
            }
        }
        impl AsyncWrite for $kind {
            async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
                Self::write(self, src).await
            }
            async fn write_vectored<'a>(
                &'a mut self,
                parts: &'a [io::IoSlice<'a>],
            ) -> io::Result<usize> {
                Self::write_vectored(self, parts).await
            }
            fn is_write_vectored(&self) -> bool {
                true
            }
            async fn close_write(&mut self) -> io::Result<()> {
                split::close_write(self)
            }
        }
        impl $kind {
            /// Borrow a half for reading and one for writing, to use both at once
            /// within one task. Dropping them does not shut down the stream.
            ///
            /// ```
            /// use ritsu::{future::try_join, io::{Listener, Stream}, LocalExecutor};
            ///
            /// LocalExecutor::new().run_until(async {
            ///     let listener = Listener::bind(([127, 0, 0, 1], 0).into())?;
            ///     let mut near = Stream::connect(listener.local_addr()?).await?;
            ///     let (mut far, _) = listener.accept().await?;
            ///     let (mut from, mut to) = near.split();
            ///     let mut byte = [0];
            ///     // Wait for the answer while the request is still being sent.
            ///     let both = try_join(from.read_exact(&mut byte), to.write_all(b"?"));
            ///     let peer = async {
            ///         let mut byte = [0];
            ///         far.read_exact(&mut byte).await?;
            ///         far.write_all(b"!").await
            ///     };
            ///     try_join(both, peer).await?;
            ///     assert_eq!(&byte, b"!");
            ///     std::io::Result::Ok(())
            /// })?;
            /// # std::io::Result::Ok(())
            /// ```
            pub fn split(&mut self) -> (ReadHalf<&Self>, WriteHalf<&Self>) {
                split::borrow(self)
            }
            /// Split into halves that separate tasks can own. This allocates
            /// once. Dropping the write half shuts down writes.
            pub fn into_split(self) -> (OwnedReadHalf<Self>, OwnedWriteHalf<Self>) {
                split::own(self)
            }
            /// Read until the slice is full. Fails with UnexpectedEof if the stream
            /// ends before. Bytes that were read before an error or a drop are gone
            /// from the stream. Use [`Transfer`] to know their number and go on.
            pub async fn read_exact(&mut self, bytes: &mut [u8]) -> io::Result<()> {
                Transfer::new(bytes).read_exact(self).await
            }
            /// Write the whole slice. After an error or a drop an unknown part has
            /// been written. Use [`Transfer`] to know it and go on.
            pub async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
                Transfer::new(bytes).write_all(self).await
            }
            /// Like `read` into several buffers, filled one after the other.
            pub async fn read_vectored(
                &mut self,
                parts: &mut [io::IoSliceMut<'_>],
            ) -> io::Result<usize> {
                self.0
                    .read_with(|mut socket| socket.read_vectored(parts))
                    .await
            }
            /// End the connection so that the peer receives everything sent before.
            ///
            /// Ends the writing side, then reads and discards until the peer ends its
            /// side too. Returns the number of discarded bytes. Fails with
            /// InvalidData after more than `max_unread` bytes and with TimedOut at
            /// `end`. The stream is closed in every case, also if the future is
            /// dropped.
            pub async fn close_gracefully(
                mut self,
                max_unread: usize,
                end: std::time::Instant,
            ) -> io::Result<usize> {
                // Writing may have ended before, which macOS reports as an error.
                split::close_write(&self)?;
                timeout_at(end, discard_tail(&mut self, max_unread, end))
                    .await
                    .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
            }
            /// End reading, writing or both at once, without waiting. Ending the
            /// writing side lets the peer see the end of the data after what was
            /// sent. macOS can fail with NotConnected once the connection has ended.
            pub fn shutdown(&self, how: std::net::Shutdown) -> io::Result<()> {
                self.0.get_ref().shutdown(how)
            }
            /// Like `write` from several buffers, one after the other.
            pub async fn write_vectored(&mut self, src: &[io::IoSlice<'_>]) -> io::Result<usize> {
                self.0
                    .write_with(|mut socket| socket.write_vectored(src))
                    .await
            }
        }
    };
}
byte_stream!(Stream);
#[cfg(unix)]
byte_stream!(UnixStream);
impl Stream {
    /// Send small writes at once instead of collecting them (`true` disables Nagle's
    /// algorithm). The default is false. Set it for protocols with small requests.
    pub fn set_nodelay(&self, value: bool) -> io::Result<()> {
        self.0.get_ref().set_nodelay(value)
    }
    /// The address of this end.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }
    /// The address of the peer. Can fail once the connection has ended.
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().peer_addr()
    }
    /// Wait for room and write some bytes from the front. Returns their number, which
    /// can be less than given. Dropping the future while it waits writes nothing.
    pub async fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_with(|mut socket| socket.write(buf)).await
    }
}
impl Datagram {
    /// Choose one peer for [`send`](Self::send) and [`recv`](Self::recv). Packets from
    /// others are then ignored. Nothing is sent and the peer need not exist.
    pub fn connect(&self, remote: SocketAddr) -> io::Result<()> {
        self.0.get_ref().connect(remote)
    }
    /// Like [`send_to`](Self::send_to) to the peer chosen with
    /// [`connect`](Self::connect). It can report that an earlier packet was refused.
    pub async fn send(&self, data: &[u8]) -> io::Result<usize> {
        self.0.write_with(|s| s.send(data)).await
    }
    /// Like [`recv_from`](Self::recv_from) from the peer chosen with
    /// [`connect`](Self::connect), or from anyone without one.
    pub async fn recv(&self, data: &mut [u8]) -> io::Result<usize> {
        self.0.read_with(|s| s.recv(data)).await
    }
}

#[cfg(test)]
mod attempt_tests {
    use super::*;
    use std::{cell::Cell, future::pending, time::Instant};
    struct Loan<'a>(&'a Cell<usize>);
    impl Drop for Loan<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn never_start_a_successor_before_timeout_cleanup() {
        let addresses = [SocketAddr::from(([127, 0, 0, 1], 7)); 3];
        let attempts = Cell::new(0);
        let retired = Cell::new(0);
        let open = |_: SocketAddr| {
            let n = attempts.get();
            assert_eq!(retired.get(), n);
            attempts.set(n + 1);
            let loan = Loan(&retired);
            async move {
                let _hold = loan;
                if n == 0 {
                    pending::<()>().await;
                }
                Ok(n)
            }
        };
        let ex = crate::LocalExecutor::new();
        let value = ex
            .run_until(connect_ordered(&addresses, Duration::from_millis(1), open))
            .unwrap();
        assert_eq!((value, attempts.get(), retired.get()), (1, 2, 2));
        shutdown_idle_timer().unwrap();
    }

    #[test]
    fn outer_timeout_retires_first_attempt_without_fallback() {
        let addresses = [SocketAddr::from(([127, 0, 0, 1], 7)); 3];
        let attempts = Cell::new(0);
        let retired = Cell::new(0);
        let operation = connect_ordered(&addresses, Duration::from_secs(30), |_| {
            attempts.set(attempts.get() + 1);
            let loan = Loan(&retired);
            async move {
                let _hold = loan;
                pending::<io::Result<()>>().await
            }
        });
        let result = crate::LocalExecutor::new().run_until(timeout_at(Instant::now(), operation));
        assert!(result.is_err());
        assert_eq!((attempts.get(), retired.get()), (1, 1));
        shutdown_idle_timer().unwrap();
    }
}
