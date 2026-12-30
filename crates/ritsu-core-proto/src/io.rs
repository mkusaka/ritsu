//! Descriptor adapter for the socket, signal and process modules shared with `ritsu`.
use crate::{datagram, source::Io};
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd},
};

pub(crate) use crate::base::{AsyncRead, AsyncWrite, Transfer};
pub use crate::{
    net::{TcpListener, TcpStream},
    source::PollState,
    udp::UdpSocket,
    unix::{UnixDatagram, UnixListener, UnixStream},
};

#[path = "../../ritsu/src/io/net.rs"]
mod options;
#[path = "../../ritsu/src/io/socket_builder.rs"]
mod socket_builder;
pub use socket_builder::SocketBuilder;

/// A nonblocking descriptor watched by the runtime.
#[derive(Debug)]
pub struct Async<T: AsFd>(pub(crate) Io<T>);

impl<T: AsFd> AsFd for Async<T> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.expose().as_fd()
    }
}
impl<T: AsFd> AsRawFd for Async<T> {
    fn as_raw_fd(&self) -> RawFd {
        self.as_fd().as_raw_fd()
    }
}

impl<T: AsFd> std::ops::Deref for Async<T> {
    type Target = Io<T>;
    fn deref(&self) -> &Io<T> {
        &self.0
    }
}

impl<T: AsFd> Async<T> {
    /// Set nonblocking mode. Outside a runtime registration waits until first use.
    pub fn new(source: T) -> io::Result<Self> {
        rustix::io::ioctl_fionbio(&source, true)?;
        let io = Io::new(source);
        io.watch_if_possible()?;
        Ok(Self(io))
    }

    pub(crate) fn own(source: T) -> Self {
        Self(Io::own(source))
    }

    /// Return the descriptor, still nonblocking, after removing its registrations.
    /// As on drop, wake pending polls to observe removal.
    pub fn into_inner(self) -> io::Result<T> {
        self.0.into_inner()
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) async fn readable(&self) -> io::Result<()> {
        self.read_with(|source| check(source, PollFlags::IN)).await
    }
}

include!("../../ritsu/src/io/connection_steps.rs");
macro_rules! connection_items {
    ($($item:item)*) => { $($item)* };
}
connection_steps!(connection_items);

fn check(source: &impl AsFd, flags: PollFlags) -> io::Result<()> {
    let mut entry = [PollFd::new(source, flags)];
    if poll_ready(poll(&mut entry, Some(&Timespec::default()))?) {
        Ok(())
    } else {
        Err(io::ErrorKind::WouldBlock.into())
    }
}

impl Async<std::net::TcpStream> {
    async fn established(fd: OwnedFd) -> io::Result<Self> {
        let stream = Self::own(fd.into());
        stream
            .write_with(|source| check(source, PollFlags::OUT))
            .await?;
        let status = stream.get_ref().take_error();
        connected(stream, status, |s| s.get_ref().peer_addr())
    }
}

// SocketBuilder calls this before applying any options.
mod driver {
    use rustix::net::{self, AddressFamily, SocketType};
    use std::{io, os::fd::OwnedFd};

    #[cfg(target_os = "linux")]
    pub(super) fn socket(domain: AddressFamily, kind: SocketType) -> io::Result<OwnedFd> {
        let flags = net::SocketFlags::NONBLOCK | net::SocketFlags::CLOEXEC;
        Ok(net::socket_with(domain, kind, flags, None)?)
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn socket(domain: AddressFamily, kind: SocketType) -> io::Result<OwnedFd> {
        let fd = net::socket(domain, kind, None)?;
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
        net::sockopt::set_socket_nosigpipe(&fd, true)?;
        rustix::io::ioctl_fionbio(&fd, true)?;
        Ok(fd)
    }
}
