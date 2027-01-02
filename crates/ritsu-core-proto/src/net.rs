//! TCP streams for the measurements.
use crate::{
    io::Async,
    split::{self, OwnedReadHalf, OwnedWriteHalf, ReadHalf, WriteHalf},
};
use std::{
    future::Future,
    io,
    net::{self, SocketAddr},
};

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
    pub async fn accept(&self) -> io::Result<TcpStream> {
        let stream = self.0.read_with(accept).await?;
        Ok(TcpStream(Async::own(stream)))
    }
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
    /// Set nonblocking mode, also on duplicates. Registration and its errors
    /// wait until an operation would block, as on a freshly accepted stream.
    pub fn from_std(socket: net::TcpStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        // Unlike an accepted socket this one may already have duplicates.
        Ok(Self(Async(crate::source::Io::new(socket))))
    }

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
    pub fn read<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        split::read(self, buffer)
    }

    /// Fill the buffer. An earlier end is an error.
    pub fn read_exact<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
    ) -> impl Future<Output = io::Result<()>> + Send + 'a {
        split::read_exact(self, buffer)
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
