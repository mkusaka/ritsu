//! OS readiness and timers backed by async-io. On Linux the reactor uses epoll.
//! Do not wrap regular files in Async. Use the bounded blocking pool instead.
pub use async_io::{Async, Timer};
use std::{
    future::{poll_fn, Future},
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    task::Poll,
    time::Duration,
};

pub async fn sleep(duration: Duration) {
    Timer::after(duration).await;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

/// Prefer the operation if both are ready. Expiration drops the future.
/// Dropping a future does not roll back writes or stop running blocking jobs.
pub async fn timeout<F: Future>(duration: Duration, future: F) -> Result<F::Output, Elapsed> {
    let mut f = std::pin::pin!(future);
    let mut deadline = std::pin::pin!(Timer::after(duration));
    poll_fn(|cx| {
        if let Poll::Ready(v) = f.as_mut().poll(cx) {
            return Poll::Ready(Ok(v));
        }
        deadline.as_mut().poll(cx).map(|_| Err(Elapsed))
    })
    .await
}

pub struct Listener(Async<TcpListener>);
pub struct Stream(Async<TcpStream>);
impl Listener {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Async::<TcpListener>::bind(addr).map(Self)
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }
    pub async fn accept(&self) -> io::Result<(Stream, SocketAddr)> {
        let (stream, addr) = self.0.accept().await?;
        Ok((Stream(stream), addr))
    }
}
impl Stream {
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        Async::<TcpStream>::connect(addr).await.map(Self)
    }
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_with(|mut socket| socket.read(buf)).await
    }
    /// Cancellation can leave a prefix written.
    pub async fn write_all(&mut self, mut buf: &[u8]) -> io::Result<()> {
        while !buf.is_empty() {
            match self.0.write_with(|mut socket| socket.write(buf)).await {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => buf = &buf[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// Nonblocking UDP socket. One successful call consumes or emits one datagram.
pub struct Datagram(Async<std::net::UdpSocket>);
impl Datagram {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Async::new(std::net::UdpSocket::bind(addr)?).map(Self)
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }

    /// An undersized buffer can truncate a packet. Empty packets are valid.
    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.0.read_with(|s| s.recv_from(buf)).await
    }
    pub async fn send_to(&self, buf: &[u8], addr: SocketAddr) -> io::Result<usize> {
        self.0.write_with(|s| s.send_to(buf, addr)).await
    }
}

/// Local stream IPC. The peer is created atomically with the first endpoint.
#[cfg(unix)]
pub struct UnixStream(Async<std::os::unix::net::UnixStream>);
#[cfg(unix)]
impl UnixStream {
    pub fn pair() -> io::Result<(Self, Self)> {
        let (a, b) = std::os::unix::net::UnixStream::pair()?;
        Ok((Self(Async::new(a)?), Self(Async::new(b)?)))
    }
    pub async fn connect(path: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Async::<std::os::unix::net::UnixStream>::connect(path)
            .await
            .map(Self)
    }
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_with(|mut socket| socket.read(buf)).await
    }
    pub async fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_with(|mut socket| socket.write(buf)).await
    }
}

#[cfg(unix)]
pub struct UnixListener(Async<std::os::unix::net::UnixListener>);
#[cfg(unix)]
impl UnixListener {
    /// The caller owns socket path cleanup.
    pub fn bind(path: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Async::new(std::os::unix::net::UnixListener::bind(path)?).map(Self)
    }
    pub async fn accept(&self) -> io::Result<UnixStream> {
        self.0.accept().await.map(|(stream, _)| UnixStream(stream))
    }
}
