//! The public descriptor API uses the same registrations as the scheduler.
use super::{Held, PollState};
use crate::moving_core::source::{Io, Readiness};
#[cfg(target_os = "linux")]
use rustix::net::SocketFlags;
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    io::Errno,
    net::{self, AddressFamily, SocketType},
};
use std::{
    fmt, io,
    net::{SocketAddr, TcpListener, TcpStream},
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd},
    os::unix::net::{SocketAddr as LocalAddr, UnixListener, UnixStream},
    path::Path,
    task::{Context, Poll},
};

/// A nonblocking descriptor. The caller must keep its descriptor identity stable.
pub struct Async<T: AsFd>(Io<T>);
pub(super) type Kept = std::sync::Arc<Readiness>;
impl<T: AsFd> Async<T> {
    /// Set nonblocking mode and register in the current driver, if any.
    pub fn new(source: T) -> io::Result<Self> {
        let io = Self::new_held(source, None)?;
        io.0.watch_if_possible()?;
        Ok(io)
    }

    fn new_held(source: T, held: Option<Held>) -> io::Result<Self> {
        #[cfg(not(miri))]
        rustix::io::ioctl_fionbio(&source, true)?;
        #[cfg(miri)]
        {
            use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
            // Miri's ioctl shim rejects rustix's erased variadic pointer.
            fcntl_setfl(&source, fcntl_getfl(&source)? | OFlags::NONBLOCK)?;
        }
        Self::from_nonblocking(source, held)
    }

    fn from_nonblocking(source: T, held: Option<Held>) -> io::Result<Self> {
        if let Some(held) = held {
            return Io::own_held(source, held).map(Self);
        }
        // An uncharged accept can be closed or read before it needs the event queue.
        Ok(Self(Io::new(source)))
    }
    pub(super) fn keep(&self) -> Kept {
        self.0.keep()
    }

    /// Borrow the nonblocking descriptor.
    pub fn get_ref(&self) -> &T {
        self.0.get_ref()
    }
    /// Remove watches and return the descriptor, still nonblocking.
    pub fn into_inner(self) -> io::Result<T> {
        self.0.into_inner()
    }
    /// Retry a nonblocking read after readiness on WouldBlock.
    pub async fn read_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.0.read_with(op).await
    }
    /// Retry a nonblocking write after readiness on WouldBlock.
    pub async fn write_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.0.write_with(op).await
    }
    /// Poll a read, retaining the subscription in state.
    pub fn poll_read_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.0.poll_read_with(state, cx, op)
    }
    /// Poll a write, retaining the subscription in state.
    pub fn poll_write_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.0.poll_write_with(state, cx, op)
    }
    /// Wait until a write attempt would not block. Another task can still
    /// use up the readiness first.
    pub async fn writable(&self) -> io::Result<()> {
        self.write_with(|s| check(s, PollFlags::OUT)).await
    }

    /// Wait until a read attempt would not block. Another task can still
    /// use up the readiness first.
    pub async fn readable(&self) -> io::Result<()> {
        self.read_with(|s| check(s, PollFlags::IN)).await
    }
}

impl<T: AsFd> AsFd for Async<T> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.get_ref().as_fd()
    }
}

impl<T: AsFd> AsRawFd for Async<T> {
    fn as_raw_fd(&self) -> RawFd {
        self.as_fd().as_raw_fd()
    }
}

impl<T: AsFd + fmt::Debug> fmt::Debug for Async<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Async").field(self.get_ref()).finish()
    }
}
#[cfg(target_os = "linux")]
pub(super) fn socket(domain: AddressFamily, kind: SocketType) -> io::Result<OwnedFd> {
    let flags = net::SocketFlags::NONBLOCK | net::SocketFlags::CLOEXEC;
    Ok(net::socket_with(domain, kind, flags, None)?)
}
#[cfg(target_os = "macos")]
pub(super) fn socket(domain: AddressFamily, kind: SocketType) -> io::Result<OwnedFd> {
    let fd = net::socket(domain, kind, None)?;
    rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
    net::sockopt::set_socket_nosigpipe(&fd, true)?;
    rustix::io::ioctl_fionbio(&fd, true)?;
    Ok(fd)
}
/// Start a connection. True means that it is still in progress.
fn connect(
    domain: AddressFamily,
    addr: &impl net::addr::SocketAddrArg,
) -> io::Result<(OwnedFd, bool)> {
    let fd = socket(domain, SocketType::STREAM)?;
    match net::connect(&fd, addr) {
        Ok(()) => Ok((fd, false)),
        Err(Errno::INPROGRESS) => Ok((fd, true)),
        Err(e) => Err(e.into()),
    }
}
include!("socket_ops.rs");

#[cfg(target_os = "macos")]
pub(crate) struct Alert(crate::moving_core::sys::events::Queue);
#[cfg(target_os = "macos")]
impl Alert {
    pub(crate) fn new() -> Option<Self> {
        crate::moving_core::sys::events::Queue::new().ok().map(Self)
    }
    pub(crate) fn wait(&self, limit: std::time::Duration) {
        let mut buffer = crate::moving_core::sys::events::Queue::buffer(1);
        self.0.wait(
            &mut buffer,
            &mut Vec::new(),
            false,
            || None,
            std::time::Instant::now().checked_add(limit),
        );
    }
    pub(crate) fn trigger(&self) {
        self.0.notify()
    }
}
