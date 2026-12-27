//! TCP streams for the measurements.
use crate::source::{Io, Side};
use std::{
    future::poll_fn,
    io::{self, Read, Write},
    net::{self, SocketAddr},
};

/// A listening socket.
pub struct TcpListener(Io<net::TcpListener>);

impl TcpListener {
    /// Listen on an address.
    pub fn bind(address: SocketAddr) -> io::Result<Self> {
        let listener = net::TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        Ok(Self(Io::new(listener)))
    }

    /// Where it listens.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }

    /// Wait for the next connection. It joins the driver at its first use.
    pub async fn accept(&mut self) -> io::Result<TcpStream> {
        let mut accepted = None;
        poll_fn(|context| {
            self.0.poll_io(context, Side::Read, None, |listener| {
                accepted = Some(accept(listener)?);
                Ok(0)
            })
        })
        .await?;
        Ok(TcpStream(Io::new(accepted.expect("no error"))))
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
pub struct TcpStream(Io<net::TcpStream>);

impl TcpStream {
    /// Take a stream that was connected elsewhere.
    pub fn from_std(stream: net::TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self(Io::new(stream)))
    }

    /// See the method of the standard library.
    pub fn set_nodelay(&self, on: bool) -> io::Result<()> {
        self.0.get_ref().set_nodelay(on)
    }

    /// Read what is there, at least one byte unless the stream has ended.
    pub async fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        poll_fn(|context| {
            let asked = Some(buffer.len());
            self.0
                .poll_io(context, Side::Read, asked, |mut stream| stream.read(buffer))
        })
        .await
    }

    /// Fill the buffer. An earlier end is an error.
    pub async fn read_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        let mut filled = 0;
        while filled < buffer.len() {
            match self.read(&mut buffer[filled..]).await? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                count => filled += count,
            }
        }
        Ok(())
    }

    /// Send all bytes.
    pub async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut sent = 0;
        while sent < bytes.len() {
            let rest = &bytes[sent..];
            sent += poll_fn(|context| {
                let asked = Some(rest.len());
                self.0
                    .poll_io(context, Side::Write, asked, |mut stream| stream.write(rest))
            })
            .await?;
        }
        Ok(())
    }
}
