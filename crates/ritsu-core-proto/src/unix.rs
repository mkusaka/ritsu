//! Sockets with a path.
//!
//! **No short transfer means anything here.** A read ends at a passed descriptor although more is
//! there, and no event follows. So no call says how much it asked for, and each sleep costs a read
//! that finds nothing.
use crate::{
    datagram,
    io::Async,
    source::{sleep, Io},
    split::{self, OwnedReadHalf, OwnedWriteHalf, ReadHalf, WriteHalf},
};
use rustix::{
    io::Errno,
    net::{AddressFamily, SocketAddrUnix, SocketType},
};
use std::{
    future::{poll_fn, Future},
    io,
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
pub struct UnixListener(pub(crate) Async<net::UnixListener>);

impl UnixListener {
    /// Listen on a new path.
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        let listener = net::UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        Ok(Self(Async::own(listener)))
    }

    /// Wait for the next connection.
    pub async fn accept(&self) -> io::Result<UnixStream> {
        let stream = self
            .0
            .read_with(|listener| Ok(listener.accept()?.0))
            .await?;
        UnixStream::own(stream)
    }
}

/// A connected stream.
pub struct UnixStream(pub(crate) Async<net::UnixStream>);

impl UnixStream {
    /// Connect to a path. Waits while the queue of the listener is full.
    pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let address = SocketAddrUnix::new(path.as_ref())?;
        let stream = stream()?;
        loop {
            match rustix::net::connect(&stream, &address) {
                Ok(()) => return Self::own(stream.into()),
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
        #[cfg(target_os = "macos")]
        for stream in [&one, &other] {
            rustix::net::sockopt::set_socket_nosigpipe(stream, true)?;
        }
        Ok((Self::own(one)?, Self::own(other)?))
    }

    fn own(stream: net::UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self(Async::own(stream)))
    }

    /// The source, for other operations such as passing a descriptor.
    pub fn io(&mut self) -> &mut Io<net::UnixStream> {
        self.0 .0.share()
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
    // A write after the peer has gone is an error and no signal. std does this for its listeners,
    // and accepted streams inherit it.
    #[cfg(target_os = "macos")]
    rustix::net::sockopt::set_socket_nosigpipe(&stream, true)?;
    rustix::io::ioctl_fionbio(&stream, true)?;
    Ok(stream)
}

/// A socket for packets, which are neither lost nor joined.
pub struct UnixDatagram(pub(crate) Async<net::UnixDatagram>);

impl UnixDatagram {
    /// Listen on a new path.
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::own(net::UnixDatagram::bind(path)?)
    }

    /// A socket without a path. It can send, but nobody can answer it.
    pub fn unbound() -> io::Result<Self> {
        Self::own(net::UnixDatagram::unbound()?)
    }

    /// Two sockets that are connected to each other.
    pub fn pair() -> io::Result<(Self, Self)> {
        let (one, other) = net::UnixDatagram::pair()?;
        Ok((Self::own(one)?, Self::own(other)?))
    }

    fn own(socket: net::UnixDatagram) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self(Async::own(socket)))
    }

    /// Receive a packet and who sent it. What does not fit into the buffer is lost.
    pub async fn recv_from(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let receive = |socket: &net::UnixDatagram| {
            datagram::receive(
                buffer,
                |space| socket.recv_from(space),
                |result| &mut result.0,
            )
        };
        self.0.read_with(receive).await
    }

    /// Receive a packet.
    pub async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let receive = |socket: &net::UnixDatagram| {
            datagram::receive(buffer, |space| socket.recv(space), |size| size)
        };
        self.0.read_with(receive).await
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

#[test]
fn receiver_pressure_is_not_a_sender_drain() {
    use crate::LocalExecutor;
    use std::task::{Context, Waker};

    let (sender, peer) = net::UnixDatagram::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    let socket = Io::new(sender);
    LocalExecutor::new().run_until(async {
        // Inject the receiver-specific error without filling the sender.
        let mut cx = Context::from_waker(Waker::noop());
        let mut sending = pin!(retry(&socket, |_| Err(Errno::NOBUFS.into())));
        assert!(sending.as_mut().poll(&mut cx).is_pending());
        let mut next = socket.write_with(|fd| fd.send(b"x"));
        assert!(Pin::new(&mut next).poll(&mut cx).is_pending());
        assert_eq!(socket.get_ref().send(b"x").unwrap(), 1);
        assert_eq!(peer.recv(&mut [0]).unwrap(), 1);
    });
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
