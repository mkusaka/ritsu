//! Sockets with a path.
//!
//! **No short transfer means anything here.** A read ends at a passed descriptor although more is
//! there, and no event follows. So no call says how much it asked for, and each sleep costs a read
//! that finds nothing.
use crate::source::{sleep, Io, Side};
use rustix::{
    io::Errno,
    net::{AddressFamily, SocketAddrUnix, SocketType},
};
use std::{
    future::{poll_fn, Future},
    io::{self, Read, Write},
    os::{
        fd::OwnedFd,
        unix::net::{self, SocketAddr},
    },
    path::Path,
    pin::{pin, Pin},
    task::Poll,
    time::Duration,
};

/// The wait for room at another socket has no event, see [`retry`].
const RETRY: Duration = Duration::from_millis(10);

/// A listening socket. Its path stays when it is dropped.
pub struct UnixListener(Io<net::UnixListener>);

impl UnixListener {
    /// Listen on a new path.
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        let listener = net::UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        Ok(Self(Io::new(listener)))
    }

    /// Wait for the next connection.
    pub async fn accept(&self) -> io::Result<UnixStream> {
        let stream = self
            .0
            .read_with(|listener| Ok(listener.accept()?.0))
            .await?;
        UnixStream::from_std(stream)
    }
}

/// A connected stream.
pub struct UnixStream(Io<net::UnixStream>);

impl UnixStream {
    /// Connect to a path. Waits while the queue of the listener is full.
    pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let address = SocketAddrUnix::new(path.as_ref())?;
        let stream = stream()?;
        loop {
            match rustix::net::connect(&stream, &address) {
                Ok(()) => return Self::from_std(stream.into()),
                // Linux has no event for that.
                Err(Errno::AGAIN) => sleep(RETRY).await,
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Two streams that are connected to each other.
    pub fn pair() -> io::Result<(Self, Self)> {
        let (one, other) = net::UnixStream::pair()?;
        Ok((Self::from_std(one)?, Self::from_std(other)?))
    }

    /// Take a stream that was connected elsewhere.
    pub fn from_std(stream: net::UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self(Io::new(stream)))
    }

    /// The source, for other operations such as passing a descriptor.
    pub fn io(&mut self) -> &mut Io<net::UnixStream> {
        &mut self.0
    }

    /// Read what is there, at least one byte unless the stream has ended.
    pub async fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        poll_fn(|context| {
            self.0
                .poll_with(context, Side::Read, |mut stream| stream.read(buffer))
        })
        .await
    }

    /// Send all bytes. Dropping this can leave a part of them sent.
    pub async fn write_all(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let count = poll_fn(|context| {
                self.0
                    .poll_with(context, Side::Write, |mut stream| stream.write(bytes))
            })
            .await?;
            bytes = &bytes[count..];
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn stream() -> io::Result<OwnedFd> {
    use rustix::net::{socket_with, SocketFlags};
    let flags = SocketFlags::NONBLOCK | SocketFlags::CLOEXEC;
    Ok(socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        flags,
        None,
    )?)
}
#[cfg(not(target_os = "linux"))]
fn stream() -> io::Result<OwnedFd> {
    let stream = rustix::net::socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
    rustix::io::fcntl_setfd(&stream, rustix::io::FdFlags::CLOEXEC)?;
    rustix::io::ioctl_fionbio(&stream, true)?;
    Ok(stream)
}

/// A socket for packets, which are neither lost nor joined.
pub struct UnixDatagram(Io<net::UnixDatagram>);

impl UnixDatagram {
    /// Listen on a new path.
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::from_std(net::UnixDatagram::bind(path)?)
    }

    /// A socket without a path. It can send, but nobody can answer it.
    pub fn unbound() -> io::Result<Self> {
        Self::from_std(net::UnixDatagram::unbound()?)
    }

    /// Two sockets that are connected to each other.
    pub fn pair() -> io::Result<(Self, Self)> {
        let (one, other) = net::UnixDatagram::pair()?;
        Ok((Self::from_std(one)?, Self::from_std(other)?))
    }

    /// Take a socket that was made elsewhere.
    pub fn from_std(socket: net::UnixDatagram) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self(Io::new(socket)))
    }

    /// Receive a packet and who sent it. What does not fit into the buffer is lost.
    pub async fn recv_from(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.0.read_with(|socket| socket.recv_from(buffer)).await
    }

    /// Receive a packet.
    pub async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read_with(|socket| socket.recv(buffer)).await
    }

    /// Send a packet to the connected peer. Waits while its queue is full.
    pub async fn send(&self, bytes: &[u8]) -> io::Result<usize> {
        retry(&self.0, |socket| socket.send(bytes)).await
    }

    /// Send a packet to a path. Waits while the queue there is full.
    pub async fn send_to(&self, bytes: &[u8], path: impl AsRef<Path>) -> io::Result<usize> {
        let path = path.as_ref();
        retry(&self.0, |socket| socket.send_to(bytes, path)).await
    }
}

/// Send, and try again after a while also without an event. A full queue belongs to the
/// receiver, and the sender may hear nothing when there is room again.
async fn retry(
    socket: &Io<net::UnixDatagram>,
    mut send: impl FnMut(&net::UnixDatagram) -> io::Result<usize>,
) -> io::Result<usize> {
    let mut attempt = |socket: &net::UnixDatagram| match send(socket) {
        // macOS says it in this way.
        Err(error) if error.raw_os_error() == Some(Errno::NOBUFS.raw_os_error()) => {
            Err(io::ErrorKind::WouldBlock.into())
        }
        result => result,
    };
    loop {
        let mut pause = pin!(sleep(RETRY));
        let mut sending = socket.write_with(&mut attempt);
        let sent = poll_fn(|context| {
            if let Poll::Ready(result) = Pin::new(&mut sending).poll(context) {
                return Poll::Ready(Some(result));
            }
            pause.as_mut().poll(context).map(|()| None)
        })
        .await;
        drop(sending);
        if let Some(result) = sent {
            return result;
        }
        match attempt(socket.get_ref()) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            result => return result,
        }
    }
}
