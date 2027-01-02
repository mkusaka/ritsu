//! TCP streams for the measurements.
use crate::{
    io::Async,
    split::{self, OwnedReadHalf, OwnedWriteHalf, ReadHalf, WriteHalf},
};
use std::{
    future::Future,
    io,
    net::{self, SocketAddr},
    sync::Arc,
};

use crate::readiness::Held;
#[doc(hidden)]
pub use crate::readiness::Release;

/// Keep the registration's seat after the socket has been dropped.
#[doc(hidden)]
pub struct Keep(#[allow(dead_code)] Arc<crate::source::Readiness>);

/// A listening socket.
#[derive(Debug)]
pub struct TcpListener(pub(crate) Async<net::TcpListener>);

impl TcpListener {
    /// Listen on an address.
    pub fn bind(address: SocketAddr) -> io::Result<Self> {
        let listener = net::TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        Ok(Self(Async::own(listener)))
    }

    /// Where it listens.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }

    /// Wait for the next connection. Any number of tasks can do so at once. It joins the driver at its first use.
    #[cfg(not(feature = "runtime-debug"))]
    pub async fn accept(&self) -> io::Result<TcpStream> {
        let stream = self.0.read_with(accept).await?;
        Ok(TcpStream(Async::own(stream)))
    }

    /// Wait for the next connection and retain this call site in the task history.
    #[cfg(feature = "runtime-debug")]
    #[track_caller]
    pub fn accept(&self) -> impl Future<Output = io::Result<TcpStream>> + '_ {
        crate::debug::at(async {
            let stream = self.0.read_with(accept).await?;
            Ok(TcpStream(Async::own(stream)))
        })
    }

    /// Admit before registering; the registration and its `Keep` share one seat.
    #[doc(hidden)]
    pub async fn accept_held(
        &self,
        admit: impl FnOnce(SocketAddr) -> Option<Release>,
    ) -> io::Result<(Option<(TcpStream, Keep)>, SocketAddr)> {
        let (socket, peer) = self.0.read_with(accept_peer).await?;
        let kept = match admit(peer) {
            Some(release) => {
                let (io, registration) = crate::source::Io::own_held(socket, Held(release))?;
                Some((TcpStream(Async(io)), Keep(registration)))
            }
            None => None,
        };
        Ok((kept, peer))
    }
}

#[cfg(target_os = "linux")]
fn accept_peer(listener: &net::TcpListener) -> io::Result<(net::TcpStream, SocketAddr)> {
    use rustix::net::{acceptfrom_with, SocketFlags};
    let (socket, peer) = acceptfrom_with(listener, SocketFlags::NONBLOCK | SocketFlags::CLOEXEC)?;
    Ok((
        socket.into(),
        peer.ok_or(io::ErrorKind::InvalidData)?.try_into()?,
    ))
}

#[cfg(not(target_os = "linux"))]
fn accept_peer(listener: &net::TcpListener) -> io::Result<(net::TcpStream, SocketAddr)> {
    let (socket, peer) = listener.accept()?;
    socket.set_nonblocking(true)?;
    Ok((socket, peer))
}

#[cfg(target_os = "linux")]
fn accept(listener: &net::TcpListener) -> io::Result<net::TcpStream> {
    use rustix::net::{accept_with, SocketFlags};
    let flags = SocketFlags::NONBLOCK | SocketFlags::CLOEXEC;
    Ok(accept_with(listener, flags)?.into())
}
#[cfg(not(target_os = "linux"))]
fn accept(listener: &net::TcpListener) -> io::Result<net::TcpStream> {
    let stream = listener.accept()?.0;
    stream.set_nonblocking(true)?;
    Ok(stream)
}

/// A connected socket.
pub struct TcpStream(pub(crate) Async<net::TcpStream>);

impl TcpStream {
    /// Connect with the default socket options.
    pub async fn connect(address: SocketAddr) -> io::Result<Self> {
        crate::io::SocketBuilder::new().connect(address).await
    }

    /// The address of the other end.
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().peer_addr()
    }

    /// See the method of the standard library.
    pub fn set_nodelay(&self, on: bool) -> io::Result<()> {
        self.0.get_ref().set_nodelay(on)
    }

    /// Read what is there, at least one byte unless the stream has ended or the buffer is
    /// empty. Dropping this loses nothing.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn read<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        let read = split::read(self, buffer);
        #[cfg(feature = "runtime-debug")]
        let read = crate::debug::at(read);
        read
    }

    /// Fill the buffer. An earlier end is an error.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn read_exact<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
    ) -> impl Future<Output = io::Result<()>> + Send + 'a {
        let read = split::read_exact(self, buffer);
        #[cfg(feature = "runtime-debug")]
        let read = crate::debug::at(read);
        read
    }

    /// Write some bytes from the front. Dropping this while it waits has written nothing.
    pub fn write<'a>(
        &'a mut self,
        bytes: &'a [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        split::write(self, bytes)
    }

    /// Send all bytes. Dropping this can leave a part of them sent.
    pub fn write_all<'a>(
        &'a mut self,
        bytes: &'a [u8],
    ) -> impl Future<Output = io::Result<()>> + Send + 'a {
        split::write_all(self, bytes)
    }

    /// Send the end without waiting for the peer. Later writes fail. An already disconnected
    /// socket counts as success.
    pub fn shutdown(&mut self) -> io::Result<()> {
        split::close_write(self)
    }

    /// Two halves that borrow the stream, for reading and writing at the same time. Dropping
    /// them does not shut it down.
    pub fn split(&mut self) -> (ReadHalf<&Self>, WriteHalf<&Self>) {
        split::borrow(self)
    }

    /// Two halves for different tasks. Dropping the write half sends the end.
    pub fn into_split(self) -> (OwnedReadHalf<Self>, OwnedWriteHalf<Self>) {
        split::own(self)
    }
}
