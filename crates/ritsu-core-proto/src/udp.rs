//! UDP sockets. One successful call takes or sends one datagram.
use crate::source::Io;
use std::{
    io,
    net::{self, SocketAddr},
};

/// A socket for datagrams.
///
/// Dropping a call that waits loses nothing: a datagram is taken in the same poll that
/// returns it.
pub struct UdpSocket(Io<net::UdpSocket>);

impl UdpSocket {
    /// Listen on an address.
    pub fn bind(address: SocketAddr) -> io::Result<Self> {
        let socket = net::UdpSocket::bind(address)?;
        socket.set_nonblocking(true)?;
        Ok(Self(Io::new(socket)))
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
    pub async fn recv_from(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.0.read_with(|socket| socket.recv_from(buffer)).await
    }

    /// Receive a datagram of the connected peer.
    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read_with(|socket| socket.recv(buffer)).await
    }

    /// Send a datagram.
    pub async fn send_to(&mut self, bytes: &[u8], peer: SocketAddr) -> io::Result<usize> {
        self.0
            .write_with(|socket| socket.send_to(bytes, peer))
            .await
    }

    /// Send a datagram to the connected peer.
    pub async fn send(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write_with(|socket| socket.send(bytes)).await
    }
}
