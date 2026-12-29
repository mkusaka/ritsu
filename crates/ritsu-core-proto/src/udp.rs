//! UDP sockets. One successful call takes or sends one datagram.
use crate::{datagram, io::Async};
use std::{
    io,
    net::{self, SocketAddr},
};

/// A socket for datagrams.
///
/// Any number of tasks can receive and send at once. Each datagram goes to one of them, see
/// [`crate::source::Io::read_with`] for the order. Dropping a call that waits loses nothing: a datagram is taken
/// in the same poll that returns it.
pub struct UdpSocket(pub(crate) Async<net::UdpSocket>);

impl UdpSocket {
    /// Listen on an address.
    pub fn bind(address: SocketAddr) -> io::Result<Self> {
        let socket = net::UdpSocket::bind(address)?;
        socket.set_nonblocking(true)?;
        Ok(Self(Async::own(socket)))
    }

    /// Where it listens.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().local_addr()
    }

    /// Exchange datagrams with this address only. An unreachable peer is an error of a
    /// later call.
    pub fn connect(&self, peer: SocketAddr) -> io::Result<()> {
        self.0.get_ref().connect(peer)
    }

    /// Receive a datagram and who sent it. What does not fit into the buffer is lost.
    pub async fn recv_from(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let receive = |socket: &net::UdpSocket| {
            datagram::receive(
                buffer,
                |space| socket.recv_from(space),
                |result| &mut result.0,
            )
        };
        self.0.read_with(receive).await
    }

    /// Receive a datagram of the connected peer.
    pub async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let receive = |socket: &net::UdpSocket| {
            datagram::receive(buffer, |space| socket.recv(space), |size| size)
        };
        self.0.read_with(receive).await
    }

    /// Send a datagram.
    pub async fn send_to(&self, bytes: &[u8], peer: SocketAddr) -> io::Result<usize> {
        self.0
            .write_with(|socket| socket.send_to(bytes, peer))
            .await
    }

    /// Send a datagram to the connected peer.
    pub async fn send(&self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write_with(|socket| socket.send(bytes)).await
    }
}
