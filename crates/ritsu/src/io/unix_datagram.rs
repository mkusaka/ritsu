//! Local datagrams addressed by filesystem path.
use super::{datagram, Async};
use crate::time::timeout;
use std::{
    io,
    net::Shutdown,
    os::unix::net::{SocketAddr as LocalAddr, UnixDatagram as Socket},
    path::Path,
    time::Duration,
};

// A full queue belongs to the receiver. The sender's own descriptor may
// report no event when that queue drains.
const FULL_QUEUE_RETRY: Duration = Duration::from_millis(10);

/// Local datagram socket. One successful call consumes or emits one packet.
/// Packets keep their boundaries and order and are not lost in transit. Sends
/// wait while the receiver's queue is full.
#[derive(Debug)]
pub struct UnixDatagram(pub(super) Async<Socket>);

impl UnixDatagram {
    /// Bind to a new path. The caller removes the path afterwards.
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::from_std(Socket::bind(path)?)
    }

    /// Create a socket without an address. It can send, but only a connected
    /// peer can reply to it.
    pub fn unbound() -> io::Result<Self> {
        Self::from_std(Socket::unbound()?)
    }

    /// Create two unnamed sockets connected to each other.
    pub fn pair() -> io::Result<(Self, Self)> {
        let (a, b) = Socket::pair()?;
        Ok((Self::from_std(a)?, Self::from_std(b)?))
    }

    /// Set the default destination and accept packets only from it.
    pub fn connect(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.0.get_ref().connect(path)
    }

    /// The bound path, or an unnamed address.
    pub fn local_addr(&self) -> io::Result<LocalAddr> {
        self.0.get_ref().local_addr()
    }

    /// The address of the connected peer.
    pub fn peer_addr(&self) -> io::Result<LocalAddr> {
        self.0.get_ref().peer_addr()
    }

    /// Receive one packet. An undersized buffer truncates it. Cancellation
    /// consumes nothing.
    pub async fn recv(&self, dst: &mut [u8]) -> io::Result<usize> {
        let receive =
            |socket: &Socket| datagram::receive(dst, |space| socket.recv(space), |size| size);
        self.0.read_with(receive).await
    }

    /// Receive one packet and the sender's address, which is unnamed for an
    /// unbound sender.
    pub async fn recv_from(&self, dst: &mut [u8]) -> io::Result<(usize, LocalAddr)> {
        let receive = |socket: &Socket| {
            datagram::receive(dst, |space| socket.recv_from(space), |result| &mut result.0)
        };
        self.0.read_with(receive).await
    }

    /// Send one packet to the connected peer. While the receiver's queue is
    /// full this also retries every 10 ms, because the sender may get no
    /// readiness event. Cancellation while waiting sends nothing.
    pub async fn send(&self, src: &[u8]) -> io::Result<usize> {
        self.send_with(|socket| socket.send(src)).await
    }

    /// Send one packet to a path. Waits like [send](Self::send).
    pub async fn send_to(&self, src: &[u8], path: impl AsRef<Path>) -> io::Result<usize> {
        let path = path.as_ref();
        self.send_with(|socket| socket.send_to(src, path)).await
    }

    /// Stop receiving, sending or both.
    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.0.get_ref().shutdown(how)
    }

    async fn send_with(
        &self,
        mut op: impl FnMut(&Socket) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            let attempt = self.0.write_with(|socket| match op(socket) {
                Err(e) if queue_is_full(&e) => Err(io::ErrorKind::WouldBlock.into()),
                result => result,
            });
            // The timeout can only expire between two attempts.
            if let Ok(result) = timeout(FULL_QUEUE_RETRY, attempt).await {
                return result;
            }
            // A new wait still sees the cleared edge. Probe the receiver directly.
            crate::coop::checkpoint().await;
            match op(self.0.get_ref()) {
                Err(e)
                    if queue_is_full(&e)
                        || matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) =>
                {
                    continue
                }
                result => return result,
            }
        }
    }
}

// macOS reports a full receiver as ENOBUFS instead of EAGAIN.
#[cfg(target_os = "macos")]
fn queue_is_full(error: &io::Error) -> bool {
    error.raw_os_error() == Some(rustix::io::Errno::NOBUFS.raw_os_error())
}
#[cfg(not(target_os = "macos"))]
fn queue_is_full(_: &io::Error) -> bool {
    false
}
