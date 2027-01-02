//! The same wrapper over async-io, for targets without a native driver.
use super::{
    polling::{PollState, Waiters},
    Held,
};
use crate::{coop, primitives::Listener};
#[cfg(unix)]
use std::os::{
    fd::{AsFd, AsRawFd, BorrowedFd, RawFd},
    unix::net::{SocketAddr as LocalAddr, UnixListener, UnixStream},
};
use std::{
    fmt,
    future::Future,
    io,
    net::{SocketAddr, TcpListener, TcpStream},
    pin::Pin,
    sync::Arc,
    task::{ready, Context, Poll, Wake, Waker},
};

/// async-io keeps one waker per direction. Register this one for every
/// poll-based task, and let it reach all of their listeners.
#[derive(Default)]
struct Fanout(Waiters);
impl Wake for Fanout {
    fn wake(self: Arc<Self>) {
        self.0.notify_guarded();
    }
}

/// One registered nonblocking descriptor. Wrap only pollable resources.
pub struct Async<T> {
    inner: async_io::Async<T>,
    polls: Polls,
    // Shared with the Keep of a counted socket. Dropped after the socket.
    held: Kept,
}

/// What [crate::io::Keep] owns.
pub(super) type Kept = Option<Arc<Held>>;

// Drops after the inner registration, including when into_inner moves it out.
#[derive(Default)]
struct Polls {
    readers: Arc<Fanout>,
    writers: Arc<Fanout>,
}

impl Drop for Polls {
    fn drop(&mut self) {
        self.readers.0.notify_guarded();
        self.writers.0.notify_guarded();
    }
}

#[cfg(unix)]
impl<T: AsFd> Async<T> {
    /// Set nonblocking mode and register. Do not concurrently change
    /// status flags through another alias of the open file.
    pub fn new(fd: T) -> io::Result<Self> {
        async_io::Async::new(fd).map(Self::wrap)
    }
}
#[cfg(windows)]
impl<T: std::os::windows::io::AsSocket> Async<T> {
    /// Set nonblocking mode and register. Do not concurrently change
    /// the mode through another alias of the socket.
    pub fn new(socket: T) -> io::Result<Self> {
        async_io::Async::new(socket).map(Self::wrap)
    }
}

impl<T> Async<T> {
    fn wrap(inner: async_io::Async<T>) -> Self {
        Self {
            inner,
            polls: Polls::default(),
            held: None,
        }
    }

    pub(super) fn keep(&self) -> Kept {
        self.held.clone()
    }

    /// Borrow the descriptor. Do not clear its nonblocking mode.
    pub fn get_ref(&self) -> &T {
        self.inner.get_ref()
    }

    /// Remove the registration and return the descriptor, which stays in
    /// nonblocking mode. As on drop, wake pending polls to observe removal.
    pub fn into_inner(self) -> io::Result<T> {
        self.inner.into_inner()
    }

    /// Run a nonblocking read operation until it stops returning WouldBlock.
    /// Cancellation removes the wait. The operation never runs while suspended.
    pub async fn read_with<R>(&self, mut op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        // async-io's own helper would let a ready socket run unbounded.
        coop::checkpoint().await;
        loop {
            match op(self.get_ref()) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => coop::retry_interrupted().await,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.inner.readable().await?;
                    coop::checkpoint().await;
                }
                result => return result,
            }
        }
    }

    /// Like [read_with](Self::read_with), waiting for write readiness.
    pub async fn write_with<R>(&self, mut op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        loop {
            coop::checkpoint().await;
            match op(self.get_ref()) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => self.inner.writable().await?,
                result => return result,
            }
        }
    }

    /// Poll form of [read_with](Self::read_with) for hand-written futures
    /// and streams. The operation runs on every call that has cooperative
    /// budget. Pending means it would block and the current waker is
    /// registered in the state. Dropping the state cancels that wait.
    pub fn poll_read_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        mut op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        let arm = |cx: &mut Context<'_>| self.inner.poll_readable(cx);
        poll_attempt(&self.polls.readers, &mut state.read, cx, arm, || {
            op(self.get_ref())
        })
    }

    /// Like [poll_read_with](Self::poll_read_with), waiting for write readiness.
    pub fn poll_write_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        mut op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        let arm = |cx: &mut Context<'_>| self.inner.poll_writable(cx);
        poll_attempt(&self.polls.writers, &mut state.write, cx, arm, || {
            op(self.get_ref())
        })
    }

    /// Wait until a write attempt would not block. Another task can still
    /// use up the readiness first.
    pub async fn writable(&self) -> io::Result<()> {
        self.inner.writable().await
    }

    /// Wait until a read attempt would not block. Another task can still
    /// use up the readiness first.
    pub async fn readable(&self) -> io::Result<()> {
        self.inner.readable().await
    }
}

fn poll_attempt<R>(
    source: &Arc<Fanout>,
    slot: &mut Option<Listener>,
    cx: &mut Context<'_>,
    mut arm: impl FnMut(&mut Context<'_>) -> Poll<io::Result<()>>,
    mut op: impl FnMut() -> io::Result<R>,
) -> Poll<io::Result<R>> {
    ready!(coop::poll_checkpoint(cx));
    loop {
        match op() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                ready!(coop::poll_retry_interrupted(cx));
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
            result => {
                *slot = None;
                return Poll::Ready(result);
            }
        }
        // Subscribe with the real waker before arming the shared interest.
        // Arming is level-triggered, so data that has already arrived counts.
        let wait = slot.get_or_insert_with(|| source.0.subscribe());
        if Pin::new(wait).poll(cx).is_ready() {
            *slot = None;
            ready!(coop::poll_checkpoint(cx));
            continue;
        }
        let shared = Waker::from(source.clone());
        match arm(&mut Context::from_waker(&shared)) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Ok(())) => ready!(coop::poll_checkpoint(cx)),
            Poll::Ready(Err(e)) => {
                *slot = None;
                return Poll::Ready(Err(e));
            }
        }
    }
}

#[cfg(unix)]
impl<T: AsFd> AsFd for Async<T> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.get_ref().as_fd()
    }
}
#[cfg(unix)]
impl<T: AsFd> AsRawFd for Async<T> {
    fn as_raw_fd(&self) -> RawFd {
        self.as_fd().as_raw_fd()
    }
}
impl<T: fmt::Debug> fmt::Debug for Async<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Async").field(self.get_ref()).finish()
    }
}

impl Async<TcpListener> {
    /// See [`TcpListener::bind`](super::TcpListener::bind).
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        async_io::Async::<TcpListener>::bind(addr).map(Self::wrap)
    }
    /// See [`TcpListener::accept`](super::TcpListener::accept).
    pub async fn accept(&self) -> io::Result<(Async<TcpStream>, SocketAddr)> {
        let (stream, addr) = self.accept_held(|_| Some(None)).await?;
        Ok((stream.expect("admitted"), addr))
    }
    /// [accept](Self::accept), closing the socket if `admit` says None.
    pub(super) async fn accept_held(
        &self,
        admit: impl FnOnce(SocketAddr) -> Option<Option<Held>>,
    ) -> io::Result<(Option<Async<TcpStream>>, SocketAddr)> {
        let (stream, addr) = self.read_with(|listener| listener.accept()).await?;
        let Some(held) = admit(addr) else {
            return Ok((None, addr));
        };
        let mut stream = Async::new(stream)?;
        stream.held = held.map(Arc::new);
        Ok((Some(stream), addr))
    }
}
impl Async<TcpStream> {
    /// See [`TcpStream::connect`](super::TcpStream::connect).
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        async_io::Async::<TcpStream>::connect(addr)
            .await
            .map(Self::wrap)
    }
}
#[cfg(unix)]
impl Async<UnixStream> {
    /// See `UnixStream::connect`.
    pub async fn connect(path: impl AsRef<std::path::Path>) -> io::Result<Self> {
        async_io::Async::<UnixStream>::connect(path)
            .await
            .map(Self::wrap)
    }
}
#[cfg(unix)]
impl Async<UnixListener> {
    /// See `UnixListener::accept`.
    pub async fn accept(&self) -> io::Result<(Async<UnixStream>, LocalAddr)> {
        let (stream, addr) = self.read_with(|listener| listener.accept()).await?;
        Ok((Async::new(stream)?, addr))
    }
}
