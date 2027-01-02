//! Socket options, peeking and conversion from and to std sockets.
use super::{datagram, Async, TcpListener, TcpStream, UdpSocket};
#[cfg(unix)]
use super::{UnixDatagram, UnixListener, UnixStream};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use rustix::net::sockopt;
#[cfg(unix)]
use std::os::{
    fd::{AsFd, AsRawFd, BorrowedFd, RawFd},
    unix::net::SocketAddr as LocalAddr,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
};

macro_rules! std_socket {
    ($socket:ident, $std:ty) => {
        impl $socket {
            /// Adopt a std socket. This sets nonblocking mode, also for
            /// every duplicate of the descriptor.
            pub fn from_std(socket: $std) -> io::Result<Self> {
                Async::new(socket).map(Self)
            }
        }
        std_socket!(@options $socket, $std);
    };
    (@options $socket:ident, $std:ty) => {
        impl $socket {
            /// Return the std socket without closing it. It stays in
            /// nonblocking mode. Call `set_nonblocking(false)` to block.
            pub fn into_std(self) -> io::Result<$std> {
                self.0.into_inner()
            }

            /// Take the pending socket error, if there is one.
            pub fn take_error(&self) -> io::Result<Option<io::Error>> {
                self.0.get_ref().take_error()
            }
        }

        /// Do not clear nonblocking mode through the borrowed descriptor.
        #[cfg(unix)]
        impl AsFd for $socket {
            fn as_fd(&self) -> BorrowedFd<'_> {
                self.0.as_fd()
            }
        }
        #[cfg(unix)]
        impl AsRawFd for $socket {
            fn as_raw_fd(&self) -> RawFd {
                self.0.as_raw_fd()
            }
        }

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        impl $socket {
            /// Size of the kernel receive buffer. Linux doubles the requested
            /// size for overhead, subject to kernel limits.
            pub fn recv_buffer_size(&self) -> io::Result<usize> {
                Ok(sockopt::socket_recv_buffer_size(self)?)
            }

            /// Request a kernel receive buffer size. The kernel can clamp it.
            /// For TCP, set it before connecting or listening with
            /// [SocketBuilder](super::SocketBuilder) to affect window scaling.
            pub fn set_recv_buffer_size(&self, bytes: usize) -> io::Result<()> {
                Ok(sockopt::set_socket_recv_buffer_size(self, bytes)?)
            }

            /// Size of the kernel send buffer. Linux doubles the requested
            /// size for overhead, subject to kernel limits.
            pub fn send_buffer_size(&self) -> io::Result<usize> {
                Ok(sockopt::socket_send_buffer_size(self)?)
            }

            /// Request a kernel send buffer size. The kernel can clamp it.
            pub fn set_send_buffer_size(&self, bytes: usize) -> io::Result<()> {
                Ok(sockopt::set_socket_send_buffer_size(self, bytes)?)
            }
        }
    };
}
std_socket!(TcpListener, std::net::TcpListener);
std_socket!(@options TcpStream, std::net::TcpStream);
std_socket!(UdpSocket, std::net::UdpSocket);
#[cfg(unix)]
std_socket!(UnixListener, std::os::unix::net::UnixListener);
#[cfg(unix)]
std_socket!(UnixStream, std::os::unix::net::UnixStream);
#[cfg(unix)]
std_socket!(UnixDatagram, std::os::unix::net::UnixDatagram);

macro_rules! ttl {
    ($socket:ident) => {
        impl $socket {
            /// Time to live of outgoing IPv4 packets.
            pub fn ttl(&self) -> io::Result<u32> {
                self.0.get_ref().ttl()
            }

            /// Set the time to live of outgoing IPv4 packets. Accepted TCP
            /// connections inherit the value of their listener.
            pub fn set_ttl(&self, ttl: u32) -> io::Result<()> {
                self.0.get_ref().set_ttl(ttl)
            }
        }
    };
}
ttl!(TcpListener);
ttl!(TcpStream);
ttl!(UdpSocket);

impl TcpStream {
    /// Whether Nagle's algorithm is disabled.
    pub fn nodelay(&self) -> io::Result<bool> {
        self.0.get_ref().nodelay()
    }

    /// Copy received bytes without consuming them. Zero on a nonempty
    /// buffer means EOF, and an empty one returns at once. Cancellation has
    /// no effect on the data.
    pub async fn peek(&self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        self.0.read_with(|socket| socket.peek(dst)).await
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl TcpStream {
    /// Whether TCP keepalive probes are enabled.
    pub fn keepalive(&self) -> io::Result<bool> {
        Ok(sockopt::socket_keepalive(self)?)
    }

    /// Enable TCP keepalive probes with the system's intervals.
    pub fn set_keepalive(&self, enabled: bool) -> io::Result<()> {
        Ok(sockopt::set_socket_keepalive(self, enabled)?)
    }

    /// How long closing waits for unsent data, or None for the default of
    /// closing in the background.
    pub fn linger(&self) -> io::Result<Option<Duration>> {
        Ok(sockopt::socket_linger(self)?.map(linger_from_os))
    }

    /// Choose what closing does with unsent data. None sends it in the
    /// background. Zero discards it and resets the connection. A positive
    /// duration makes the thread that drops the stream block until the data
    /// is acknowledged or time runs out, even in nonblocking mode. Avoid it
    /// on executor threads and prefer [close_gracefully](Self::close_gracefully).
    /// Linux rounds up to seconds.
    pub fn set_linger(&self, linger: Option<Duration>) -> io::Result<()> {
        let linger = linger.map(linger_to_os).transpose()?;
        Ok(sockopt::set_socket_linger(self, linger)?)
    }
}

// rustix passes SO_LINGER in seconds. macOS reads that option in ticks of
// 10 ms and stores it in 16 bits.
#[cfg(target_os = "macos")]
fn linger_to_os(linger: Duration) -> io::Result<Duration> {
    let ticks = linger.as_nanos().div_ceil(10_000_000);
    match i16::try_from(ticks) {
        Ok(ticks) => Ok(Duration::from_secs(ticks as u64)),
        Err(_) => Err(io::ErrorKind::InvalidInput.into()),
    }
}
#[cfg(target_os = "macos")]
fn linger_from_os(ticks: Duration) -> Duration {
    ticks / 100
}
#[cfg(target_os = "linux")]
fn linger_to_os(linger: Duration) -> io::Result<Duration> {
    Ok(linger)
}
#[cfg(target_os = "linux")]
fn linger_from_os(linger: Duration) -> Duration {
    linger
}

impl UdpSocket {
    /// The address set by [connect](Self::connect).
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().peer_addr()
    }

    /// Copy the next packet without consuming it. An undersized buffer
    /// truncates the copy. Cancellation has no effect on the packet.
    pub async fn peek_from(&self, dst: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let peek = |socket: &std::net::UdpSocket| {
            datagram::receive(dst, |space| socket.peek_from(space), |result| &mut result.0)
        };
        self.0.read_with(peek).await
    }

    /// Copy the next packet from the connected peer without consuming it.
    pub async fn peek(&self, dst: &mut [u8]) -> io::Result<usize> {
        let peek = |socket: &std::net::UdpSocket| {
            datagram::receive(dst, |space| socket.peek(space), |size| size)
        };
        self.0.read_with(peek).await
    }

    /// Whether sending to a broadcast address is allowed.
    pub fn broadcast(&self) -> io::Result<bool> {
        self.0.get_ref().broadcast()
    }

    /// Allow sending to a broadcast address.
    pub fn set_broadcast(&self, enabled: bool) -> io::Result<()> {
        self.0.get_ref().set_broadcast(enabled)
    }

    /// Receive packets for an IPv4 group on the interface that has the given
    /// address. Use the unspecified address to let the system choose. Several
    /// receivers on one host need [SocketBuilder](super::SocketBuilder) with
    /// address reuse.
    pub fn join_multicast_v4(&self, group: Ipv4Addr, interface: Ipv4Addr) -> io::Result<()> {
        self.0.get_ref().join_multicast_v4(&group, &interface)
    }

    /// Undo [join_multicast_v4](Self::join_multicast_v4) with the same arguments.
    pub fn leave_multicast_v4(&self, group: Ipv4Addr, interface: Ipv4Addr) -> io::Result<()> {
        self.0.get_ref().leave_multicast_v4(&group, &interface)
    }

    /// Receive packets for an IPv6 group on an interface index. Zero lets the
    /// system choose.
    pub fn join_multicast_v6(&self, group: Ipv6Addr, interface: u32) -> io::Result<()> {
        self.0.get_ref().join_multicast_v6(&group, interface)
    }

    /// Undo [join_multicast_v6](Self::join_multicast_v6) with the same arguments.
    pub fn leave_multicast_v6(&self, group: Ipv6Addr, interface: u32) -> io::Result<()> {
        self.0.get_ref().leave_multicast_v6(&group, interface)
    }

    /// Whether this host also receives the IPv4 multicast packets it sends.
    pub fn multicast_loop_v4(&self) -> io::Result<bool> {
        self.0.get_ref().multicast_loop_v4()
    }

    /// Choose whether this host also receives the IPv4 multicast packets it sends.
    pub fn set_multicast_loop_v4(&self, enabled: bool) -> io::Result<()> {
        self.0.get_ref().set_multicast_loop_v4(enabled)
    }

    /// Time to live of outgoing IPv4 multicast packets. The default is one.
    pub fn multicast_ttl_v4(&self) -> io::Result<u32> {
        self.0.get_ref().multicast_ttl_v4()
    }

    /// Set the time to live of outgoing IPv4 multicast packets.
    pub fn set_multicast_ttl_v4(&self, ttl: u32) -> io::Result<()> {
        self.0.get_ref().set_multicast_ttl_v4(ttl)
    }

    /// Send IPv4 multicast packets through the interface with this address.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn set_multicast_interface_v4(&self, interface: Ipv4Addr) -> io::Result<()> {
        Ok(sockopt::set_ip_multicast_if(self, &interface)?)
    }
}

#[cfg(unix)]
impl UnixListener {
    /// The bound path, or an unnamed or abstract address.
    pub fn local_addr(&self) -> io::Result<LocalAddr> {
        self.0.get_ref().local_addr()
    }
}

#[cfg(unix)]
impl UnixStream {
    /// The address of this end. Connected clients are usually unnamed.
    pub fn local_addr(&self) -> io::Result<LocalAddr> {
        self.0.get_ref().local_addr()
    }

    /// The address of the other end.
    pub fn peer_addr(&self) -> io::Result<LocalAddr> {
        self.0.get_ref().peer_addr()
    }
}
