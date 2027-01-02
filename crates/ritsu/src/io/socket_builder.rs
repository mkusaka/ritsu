//! Options that must be set before a socket is bound or connected.
use super::{driver, Async, TcpListener, TcpStream, UdpSocket};
use rustix::{
    io::Errno,
    net::{self, sockopt, AddressFamily, SocketType},
};
use std::{io, net::SocketAddr, os::fd::OwnedFd};

const DEFAULT_BACKLOG: u32 = 1024;

/// Creates TCP and UDP sockets with options that take effect before binding
/// or connecting. Unset options keep the system default except for listener
/// address reuse and backlog. The builder can be reused.
///
/// ```no_run
/// # fn main() -> std::io::Result<()> {
/// let listener = ritsu::io::SocketBuilder::new()
///     .reuse_port(true)
///     .backlog(4096)
///     .listen(([0, 0, 0, 0], 8080).into())?;
/// # drop(listener); Ok(()) }
/// ```
#[derive(Clone, Debug, Default)]
pub struct SocketBuilder {
    reuse_address: Option<bool>,
    reuse_port: Option<bool>,
    only_v6: Option<bool>,
    recv_buffer: Option<usize>,
    send_buffer: Option<usize>,
    backlog: Option<u32>,
}

impl SocketBuilder {
    /// Start without any option.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set SO_REUSEADDR. Listeners enable it unless this is false, so a
    /// restarted server can bind while old connections linger.
    pub fn reuse_address(mut self, enabled: bool) -> Self {
        self.reuse_address = Some(enabled);
        self
    }

    /// Set SO_REUSEPORT, so several sockets can bind the same address. Linux
    /// distributes connections and packets among them. macOS does not.
    pub fn reuse_port(mut self, enabled: bool) -> Self {
        self.reuse_port = Some(enabled);
        self
    }

    /// Choose whether an IPv6 socket refuses IPv4-mapped addresses. This has
    /// no effect on IPv4 sockets.
    pub fn only_v6(mut self, enabled: bool) -> Self {
        self.only_v6 = Some(enabled);
        self
    }

    /// Request a kernel receive buffer size. Accepted connections inherit it.
    pub fn recv_buffer_size(mut self, bytes: usize) -> Self {
        self.recv_buffer = Some(bytes);
        self
    }

    /// Request a kernel send buffer size. Accepted connections inherit it.
    pub fn send_buffer_size(mut self, bytes: usize) -> Self {
        self.send_buffer = Some(bytes);
        self
    }

    /// Limit connections waiting for accept. The default is 1024. The kernel
    /// clamps it to its own limit.
    pub fn backlog(mut self, connections: u32) -> Self {
        self.backlog = Some(connections);
        self
    }

    /// Bind a TCP listener.
    pub fn listen(&self, addr: SocketAddr) -> io::Result<TcpListener> {
        let fd = self.socket(addr, SocketType::STREAM, true)?;
        net::bind(&fd, &addr)?;
        let backlog = self.backlog.unwrap_or(DEFAULT_BACKLOG);
        net::listen(&fd, i32::try_from(backlog).unwrap_or(i32::MAX))?;
        Async::new(fd.into()).map(TcpListener)
    }

    /// Open a TCP connection. Backlog does not apply. The system decides how long it
    /// tries, often more than a minute, so put a timeout around this. Dropping the future
    /// closes the socket, but the peer may already have seen a connection.
    pub async fn connect(&self, addr: SocketAddr) -> io::Result<TcpStream> {
        let fd = self.socket(addr, SocketType::STREAM, false)?;
        match net::connect(&fd, &addr) {
            Ok(()) | Err(Errno::INPROGRESS) => (),
            Err(e) => return Err(e.into()),
        }
        Async::<std::net::TcpStream>::established(fd)
            .await
            .map(TcpStream::adopt)
    }

    /// Bind a UDP socket. Backlog does not apply.
    pub fn datagram(&self, addr: SocketAddr) -> io::Result<UdpSocket> {
        let fd = self.socket(addr, SocketType::DGRAM, false)?;
        net::bind(&fd, &addr)?;
        Async::new(fd.into()).map(UdpSocket)
    }

    fn socket(&self, addr: SocketAddr, kind: SocketType, reuse: bool) -> io::Result<OwnedFd> {
        let domain = if addr.is_ipv4() {
            AddressFamily::INET
        } else {
            AddressFamily::INET6
        };
        let fd = driver::socket(domain, kind)?;
        if self.reuse_address.unwrap_or(reuse) {
            sockopt::set_socket_reuseaddr(&fd, true)?;
        }
        if let Some(enabled) = self.reuse_port {
            sockopt::set_socket_reuseport(&fd, enabled)?;
        }
        if let (Some(enabled), SocketAddr::V6(_)) = (self.only_v6, addr) {
            sockopt::set_ipv6_v6only(&fd, enabled)?;
        }
        if let Some(bytes) = self.recv_buffer {
            sockopt::set_socket_recv_buffer_size(&fd, bytes)?;
        }
        if let Some(bytes) = self.send_buffer {
            sockopt::set_socket_send_buffer_size(&fd, bytes)?;
        }
        Ok(fd)
    }
}

#[test]
fn listener_defaults_and_explicit_opt_out() {
    assert_eq!(DEFAULT_BACKLOG, 1024);
    let addr = ([127, 0, 0, 1], 0).into();
    let listener = SocketBuilder::new().listen(addr).unwrap();
    assert!(sockopt::socket_reuseaddr(listener.0.get_ref()).unwrap());
    let listener = SocketBuilder::new()
        .reuse_address(false)
        .backlog(u32::MAX)
        .listen(addr)
        .unwrap();
    assert!(!sockopt::socket_reuseaddr(listener.0.get_ref()).unwrap());
}
