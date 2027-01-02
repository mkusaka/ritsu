//! Sockets and the traits for byte streams. Timers are in [`crate::time`].
//!
//! | Use | For |
//! | --- | --- |
//! | [`TcpListener`], [`TcpStream`] | TCP |
//! | [`UdpSocket`] | UDP |
//! | `UnixListener`, `UnixStream`, `UnixDatagram` | Local sockets on Unix |
//! | `SocketBuilder` | Options that must be set before binding, on Linux and macOS |
//! | [`AsyncRead`], [`AsyncWrite`], [`BufReader`] | Code that works with any stream |
//! | [`Transfer`], [`CopyState`] | Transfers that continue after a cancellation |
//! | [`Async`] | Another nonblocking descriptor |
//!
//! Ritsu sockets and timers need no runtime setup and may move between threads
//! and runtimes. Other streams can have their own executor requirements.
//!
//! # Cancellation
//!
//! Dropping a pending socket read, write, accept or receive transfers nothing.
//! Other streams can have different cancellation rules. Calls that take several
//! steps, such as `read_exact` and `write_all`, can stop in the middle. Use
//! [`Transfer`] to keep their progress.
mod connect;
mod connect_steps;
#[cfg(target_os = "macos")]
#[path = "io/kqueue.rs"]
pub(crate) mod driver;
#[cfg(target_os = "linux")]
#[path = "io/linux.rs"]
pub(crate) mod driver;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[path = "io/fallback.rs"]
pub(crate) mod driver;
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
#[cfg(target_os = "macos")]
pub(crate) use driver::Alert;
pub use driver::Async;
pub use polling::{poll_read_some, PollRead, PollState, PollWrite};
pub(crate) mod interval;
pub(crate) mod time;
use crate::time::{now, timeout_at};
use std::{
    future::Future,
    io::{self, Read, Write},
    net::SocketAddr,
    time::Duration,
};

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
    /// while it has nothing to run. This can avoid a wake from another thread.
    ///
    /// A socket belongs to the thread that creates it and follows its task to
    /// another thread once. Used from more threads, it falls back to the
    /// reactor thread. A timer belongs to the thread that polled it last.
    /// If a task blocks its thread, the reactor can help deliver events and
    /// timers after roughly 20 ms. It cannot run tasks on the blocked thread.
    ///
    /// Each thread opens three descriptors on Linux and one on macOS. The
    /// reactor stops periodic checks when all owners are idle.
    ///
    /// Linux and macOS only. A thread that cannot create its queue, and every
    /// thread on other targets, uses the reactor thread.
    #[default]
    Worker,
}

/// Called once when an accepted socket and its [Keep] are both gone.
///
/// Hidden and outside the stable promise, like [TcpListener::accept_held]. It
/// is how the server of ritsu-http counts a connection while it is open.
#[doc(hidden)]
#[derive(Clone)]
pub struct Release(std::sync::Arc<Box<dyn Fn() + Send + Sync>>);

impl Release {
    /// One release for as many sockets as share a clone of it. A thin pointer,
    /// so that a socket pays one word for it.
    pub fn new(release: impl Fn() + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(Box::new(release)))
    }

    /// Run it, as the last owner of a socket does.
    pub fn run(&self) {
        (self.0)()
    }
}

/// Calls its release when dropped.
pub(crate) struct Held(Release);
impl Drop for Held {
    fn drop(&mut self) {
        self.0.run()
    }
}

/// A share in the release of an accepted socket, for the task that serves it.
#[doc(hidden)]
pub struct Keep(#[allow(dead_code)] driver::Kept);

/// A TCP socket that accepts connections. Dropping it closes the socket.
/// Connections that were not accepted yet are then reset.
///
/// ```
/// use ritsu::{future::try_join, io::{TcpListener, TcpStream}, LocalExecutor};
///
/// LocalExecutor::new().run_until(async {
///     // Port 0 lets the system choose.
///     let listener = TcpListener::bind(([127, 0, 0, 1], 0).into())?;
///     let address = listener.local_addr()?;
///     let server = async {
///         let (mut stream, _peer) = listener.accept().await?;
///         let mut request = [0; 4];
///         stream.read_exact(&mut request).await?;
///         assert_eq!(&request, b"ping");
///         stream.write_all(b"pong").await
///     };
///     let client = async {
///         let mut stream = TcpStream::connect(address).await?;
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
pub struct TcpListener(Async<std::net::TcpListener>);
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
pub struct TcpStream(Async<std::net::TcpStream>);
impl TcpListener {
    /// Bind to an address and start to listen. Does not wait. Port 0 lets the
    /// system choose, see [`local_addr`](Self::local_addr).
    ///
    /// Unlike Tokio's bind, this takes one resolved address and does no name
    /// lookup. It uses the settings of [`std::net::TcpListener::bind`].
    /// [`SocketBuilder`] offers others, such as a longer queue of waiting connections.
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Async::<std::net::TcpListener>::bind(addr).map(Self)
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
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        let (stream, addr) = self.0.accept().await?;
        Ok((TcpStream(stream), addr))
    }
}
impl TcpListener {
    /// [accept](Self::accept) for a server that counts its sockets. `admit` sees
    /// the peer before the socket is registered, and None closes it at once.
    /// Otherwise the release runs once, after the stream (wherever it moved:
    /// TLS, WebSocket, split halves) and the [Keep] are gone, or when
    /// [into_std](TcpStream::into_std) takes the socket out of Ritsu.
    #[doc(hidden)]
    pub async fn accept_held(
        &self,
        admit: impl FnOnce(SocketAddr) -> Option<Release>,
    ) -> io::Result<(Option<(TcpStream, Keep)>, SocketAddr)> {
        let admit = |peer| admit(peer).map(|release| Some(Held(release)));
        let (stream, addr) = self.0.accept_held(admit).await?;
        let kept = stream.map(|stream| {
            let keep = Keep(stream.keep());
            (TcpStream(stream), keep)
        });
        Ok((kept, addr))
    }
}
impl TcpStream {
    /// Connect to the first address that answers. Start with the first list entry, then alternate
    /// IPv4 and IPv6 while both remain, preserving list order within each family. Each entry,
    /// including duplicates, counts separately. Start the next after 250 ms or at once on failure.
    /// At most eight run across both families, each for `per_attempt` at most.
    ///
    /// The others are closed before this returns, and all of them if it is dropped. A peer may
    /// already have seen such a connection. If all fail, returns the error of the last
    /// address in the list, even if another attempt finished later.
    ///
    /// # Errors
    /// InvalidInput for an empty list and for a time of zero or one that the clock cannot express.
    pub async fn connect_any(addresses: &[SocketAddr], per_attempt: Duration) -> io::Result<Self> {
        connect::first_connected(addresses, per_attempt, Self::connect).await
    }

    /// Resolve on the supplied blocking pool, for example
    /// [`FileSystem::shared`](crate::fs::FileSystem::shared), and connect
    /// to the first that answers, see [`connect_any`](Self::connect_any). The per-attempt duration excludes name resolution, which has
    /// [30 seconds](crate::fs::FileSystem::resolve). Wrap the whole call in
    /// [timeout](crate::time::timeout) for one limit on everything.
    ///
    /// ```no_run
    /// use ritsu::{fs::FileSystem, io::TcpStream, LocalExecutor};
    /// use std::time::Duration;
    ///
    /// let fs = FileSystem::shared();
    /// let each = Duration::from_secs(5);
    /// let stream = LocalExecutor::new()
    ///     .run_until(TcpStream::connect_host(fs, "example.com", 80, each))?;
    /// println!("connected to {}", stream.peer_addr()?);
    /// # std::io::Result::Ok(())
    /// ```
    pub async fn connect_host(
        resolver: &crate::fs::FileSystem,
        host: impl Into<String>,
        port: u16,
        per_attempt: Duration,
    ) -> io::Result<Self> {
        connect::attempt_deadline(per_attempt)?;
        let addresses = resolver.resolve(host, port).await?;
        if addresses.is_empty() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        Self::connect_any(&addresses, per_attempt).await
    }
    /// Connect to a resolved address. For a hostname and port use
    /// [`Self::connect_host`]. The system decides how long it tries, often more than
    /// a minute, so wrap this in [`timeout`](crate::time::timeout). Dropping the future closes the socket,
    /// but the peer may already have seen the connection.
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        Async::<std::net::TcpStream>::connect(addr).await.map(Self)
    }
    /// Wait for bytes and read as many as are there and fit. Zero means that the
    /// peer has ended its side, unless `buf` is empty. Then this returns at once, also if
    /// the stream has failed. Dropping the future loses no bytes.
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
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
/// use ritsu::{io::UdpSocket, LocalExecutor};
///
/// LocalExecutor::new().run_until(async {
///     let server = UdpSocket::bind(([127, 0, 0, 1], 0).into())?;
///     let client = UdpSocket::bind(([127, 0, 0, 1], 0).into())?;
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
pub struct UdpSocket(Async<std::net::UdpSocket>);
impl UdpSocket {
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
        let receive = |s: &std::net::UdpSocket| {
            datagram::receive(buf, |space| s.recv_from(space), |result| &mut result.0)
        };
        self.0.read_with(receive).await
    }
    /// Send one packet, after waiting for room in the send buffer. Success does not
    /// mean that it arrives. Dropping the future while it waits sends nothing.
    pub async fn send_to(&self, buf: &[u8], addr: SocketAddr) -> io::Result<usize> {
        self.0.write_with(|s| s.send_to(buf, addr)).await
    }
}

/// A local stream connection, by path or as a [`pair`](Self::pair). It behaves like
/// [`TcpStream`].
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
    /// # Errors
    /// Besides the usual errors, such as NotFound for a missing path, this fails at once
    /// if the queue of the listener is full. It does not wait for a place, because no
    /// system reports when there is one. Tokio, mio and async-io pass the error on too.
    ///
    /// | System | Error | What to do |
    /// | --- | --- | --- |
    /// | Linux | WouldBlock | The listener is there but busy. Try again after a pause |
    /// | macOS | ConnectionRefused | The same as without a listener, so trying again can be useless |
    pub async fn connect(path: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Async::<std::os::unix::net::UnixStream>::connect(path)
            .await
            .map(Self)
    }
    /// Like [`TcpStream::read`].
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.0.read_with(|mut socket| socket.read(buf)).await
    }
    /// Like [`TcpStream::write`].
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
    /// see [`TcpListener::accept`].
    pub async fn accept(&self) -> io::Result<UnixStream> {
        self.0.accept().await.map(|(stream, _)| UnixStream(stream))
    }
}

mod borrowed;
mod datagram;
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
pub use append::{append_from, lend, MOST_LENT};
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
///
/// # Pending
///
/// A poll may be pending although input is there, for example to give way to other
/// tasks. It must then wake its task before it returns, not later. In
/// [`coop::look`](crate::coop::look) callers take a pending poll without a wake for a
/// stream that has no input, so a source that remembers its readiness asks the system there,
/// see [`coop::looks`](crate::coop::looks).
/// An HTTP client that reuses a connection on that evidence could take old bytes for its
/// next response.
pub trait AsyncRead: Send {
    /// Wait for bytes, read some and return their number, which can be less than the
    /// buffer holds. Zero means the end, unless the buffer is empty.
    fn read<'a>(
        &'a mut self,
        dst: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a;
    /// Append at most `limit` bytes to the vector and return their number. Zero
    /// means EOF, unless the limit is zero. Existing bytes must be preserved.
    /// Dropping the future leaves the vector as it was and loses no input that
    /// [read](Self::read) would keep; `Interrupted` also leaves it unchanged.
    ///
    /// Sockets take memory only once input has arrived, and only for what has
    /// arrived. A connection that waits like this holds no buffer. The default
    /// extends the vector by the limit for the whole wait, which is correct for
    /// every reader, and fails if there is not enough memory for the limit.
    /// [append_from] helps to do better.
    fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        async move {
            let mut space = append::Space::new(dst, limit)?;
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
        async move {
            let first = parts
                .iter()
                .find(|part| !part.is_empty())
                .map_or(&[][..], |part| &**part);
            let n = self.write(first).await?;
            if n > first.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(n)
        }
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
            /// use ritsu::{future::try_join, io::{TcpListener, TcpStream}, LocalExecutor};
            ///
            /// LocalExecutor::new().run_until(async {
            ///     let listener = TcpListener::bind(([127, 0, 0, 1], 0).into())?;
            ///     let mut near = TcpStream::connect(listener.local_addr()?).await?;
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
                    .write_with(|mut socket| match src {
                        [part] if !part.is_empty() => socket.write(part),
                        _ => socket.write_vectored(src),
                    })
                    .await
            }
        }
    };
}
byte_stream!(TcpStream);
#[cfg(unix)]
byte_stream!(UnixStream);
impl TcpStream {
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
impl UdpSocket {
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
        let receive =
            |s: &std::net::UdpSocket| datagram::receive(data, |space| s.recv(space), |size| size);
        self.0.read_with(receive).await
    }
}
