#![cfg(any(target_os = "linux", target_os = "macos"))]
use ritsu::{
    io::{
        SocketBuilder, TcpListener, TcpStream, UdpSocket, UnixDatagram, UnixListener, UnixStream,
    },
    time::timeout,
    LocalExecutor,
};
use std::{
    future::Future,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::{AsFd, AsRawFd},
    path::PathBuf,
    time::Duration,
};
const LIMIT: Duration = Duration::from_secs(20);

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("test timed out")
}
fn loopback() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}
async fn accept_one(listener: &TcpListener, client: TcpStream) -> (TcpStream, TcpStream) {
    (client, listener.accept().await.unwrap().0)
}
/// A private directory for socket paths, removed on drop.
struct Directory(PathBuf);
impl Directory {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("ritsu-{}-{name}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn stream_options_round_trip_and_zero_linger_resets() {
    within(async {
        let listener = TcpListener::bind(loopback()).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await;
        let (client, mut server) = accept_one(&listener, client.unwrap()).await;
        client.set_ttl(42).unwrap();
        assert_eq!(client.ttl().unwrap(), 42);
        client.set_nodelay(true).unwrap();
        assert!(client.nodelay().unwrap());
        assert!(!client.keepalive().unwrap());
        client.set_keepalive(true).unwrap();
        assert!(client.keepalive().unwrap());
        assert!(client.take_error().unwrap().is_none());
        assert_eq!(client.linger().unwrap(), None);
        for linger in [Some(Duration::from_secs(3)), None, Some(Duration::ZERO)] {
            client.set_linger(linger).unwrap();
            assert_eq!(client.linger().unwrap(), linger);
        }
        client.set_send_buffer_size(64 * 1024).unwrap();
        assert!(client.send_buffer_size().unwrap() >= 64 * 1024);
        client.set_recv_buffer_size(64 * 1024).unwrap();
        assert!(client.recv_buffer_size().unwrap() >= 64 * 1024);
        assert!(format!("{client:?}").contains("Stream"));
        drop(client);
        let error = server.read(&mut [0]).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ConnectionReset);
    });
}

#[test]
fn peek_leaves_data_for_the_next_read() {
    within(async {
        let listener = TcpListener::bind(loopback()).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await;
        let (client, mut server) = accept_one(&listener, client.unwrap()).await;
        let mut bytes = [0; 4];
        let waiting = timeout(Duration::from_millis(1), client.peek(&mut bytes));
        assert!(waiting.await.is_err());
        server.write_all(b"x").await.unwrap();
        let mut client = client;
        for _ in 0..2 {
            assert_eq!(client.peek(&mut bytes).await.unwrap(), 1);
        }
        assert_eq!(client.read(&mut bytes).await.unwrap(), 1);
        drop(server);
        assert_eq!(client.peek(&mut bytes).await.unwrap(), 0);

        let a = UdpSocket::bind(loopback()).unwrap();
        let b = UdpSocket::bind(loopback()).unwrap();
        a.connect(b.local_addr().unwrap()).unwrap();
        assert_eq!(a.peer_addr().unwrap(), b.local_addr().unwrap());
        a.send(b"packet").await.unwrap();
        let (n, from) = b.peek_from(&mut bytes).await.unwrap();
        assert_eq!((n, from), (4, a.local_addr().unwrap()));
        assert_eq!(b.peek(&mut [0; 16]).await.unwrap(), 6);
        assert_eq!(b.recv(&mut [0; 16]).await.unwrap(), 6);
    });
}

#[test]
fn builder_options_apply_before_bind_and_connect() {
    within(async {
        let builder = SocketBuilder::new()
            .reuse_port(true)
            .recv_buffer_size(32 * 1024)
            .send_buffer_size(32 * 1024)
            .backlog(16);
        let first = builder.listen(loopback()).unwrap();
        let addr = first.local_addr().unwrap();
        let second = builder.listen(addr).unwrap();
        assert_eq!(second.local_addr().unwrap(), addr);
        assert!(first.recv_buffer_size().unwrap() >= 32 * 1024);
        let plain = SocketBuilder::new().listen(addr).unwrap_err();
        assert_eq!(plain.kind(), ErrorKind::AddrInUse);
        drop(second);
        let client = builder.connect(addr).await.unwrap();
        assert!(client.send_buffer_size().unwrap() >= 32 * 1024);
        let (mut client, mut server) = accept_one(&first, client).await;
        client.write_all(b"ok").await.unwrap();
        server.read_exact(&mut [0; 2]).await.unwrap();
        drop((first, client, server));
        let refused = SocketBuilder::new().connect(addr).await.unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::ConnectionRefused);

        let shared = SocketBuilder::new().reuse_address(true).reuse_port(true);
        let a = shared.datagram(loopback()).unwrap();
        let _b = shared.datagram(a.local_addr().unwrap()).unwrap();
        // Hosts without IPv6 may refuse the family.
        let six = SocketAddr::from((Ipv6Addr::LOCALHOST, 0));
        if let Ok(listener) = SocketBuilder::new().only_v6(true).listen(six) {
            assert!(listener.local_addr().unwrap().is_ipv6());
        }
    });
}

#[test]
fn broadcast_and_multicast_options() {
    let group = Ipv4Addr::new(239, 255, 77, 77);
    let socket = SocketBuilder::new()
        .reuse_address(true)
        .datagram(([0, 0, 0, 0], 0).into())
        .unwrap();
    assert!(!socket.broadcast().unwrap());
    socket.set_broadcast(true).unwrap();
    assert!(socket.broadcast().unwrap());
    socket.set_multicast_ttl_v4(3).unwrap();
    assert_eq!(socket.multicast_ttl_v4().unwrap(), 3);
    socket.set_multicast_loop_v4(true).unwrap();
    assert!(socket.multicast_loop_v4().unwrap());
    socket
        .join_multicast_v4(group, Ipv4Addr::LOCALHOST)
        .unwrap();
    // Linux delivery over loopback depends on the host's routes.
    #[cfg(target_os = "macos")]
    within(async {
        let port = socket.local_addr().unwrap().port();
        let sender = UdpSocket::bind(loopback()).unwrap();
        sender
            .set_multicast_interface_v4(Ipv4Addr::LOCALHOST)
            .unwrap();
        sender.send_to(b"all", (group, port).into()).await.unwrap();
        let mut bytes = [0; 8];
        let (n, from) = socket.recv_from(&mut bytes).await.unwrap();
        assert_eq!(&bytes[..n], b"all");
        assert_eq!(from, sender.local_addr().unwrap());
    });
    socket
        .leave_multicast_v4(group, Ipv4Addr::LOCALHOST)
        .unwrap();
    assert!(socket
        .leave_multicast_v4(group, Ipv4Addr::LOCALHOST)
        .is_err());
    assert!(socket
        .join_multicast_v4(Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST)
        .is_err());
}

#[test]
fn std_sockets_convert_both_ways() {
    within(async {
        let listener = std::net::TcpListener::bind(loopback()).unwrap();
        let listener = TcpListener::from_std(listener).unwrap();
        let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let number = client.as_raw_fd();
        let client = TcpStream::from_std(client).unwrap();
        assert_eq!(client.as_raw_fd(), number);
        assert_eq!(client.as_fd().as_raw_fd(), number);
        let (client, mut server) = accept_one(&listener, client).await;
        server.write_all(b"s").await.unwrap();
        let mut client = client.into_std().unwrap();
        client.set_nonblocking(false).unwrap();
        let mut byte = [0];
        client.read_exact(&mut byte).unwrap();
        client.write_all(&byte).unwrap();
        server.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"s");
        // A nonblocking std socket is what remains without the reset.
        let mut raw = server.into_std().unwrap();
        assert_eq!(
            raw.read(&mut byte).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    });
}

#[test]
fn unix_addresses_and_datagrams_by_path() {
    let directory = Directory::new("datagram");
    within(async {
        let path = directory.0.join("listen");
        let listener = UnixListener::bind(&path).unwrap();
        assert_eq!(listener.local_addr().unwrap().as_pathname(), Some(&*path));
        let client = UnixStream::connect(&path).await.unwrap();
        assert_eq!(client.peer_addr().unwrap().as_pathname(), Some(&*path));
        assert!(client.local_addr().unwrap().is_unnamed());

        let (left, right) = (directory.0.join("a"), directory.0.join("b"));
        let a = UnixDatagram::bind(&left).unwrap();
        let b = UnixDatagram::bind(&right).unwrap();
        a.send_to(b"hello", &right).await.unwrap();
        let mut bytes = [0; 8];
        let (n, from) = b.recv_from(&mut bytes).await.unwrap();
        assert_eq!(&bytes[..n], b"hello");
        assert_eq!(from.as_pathname(), Some(&*left));
        b.connect(&left).unwrap();
        assert_eq!(b.peer_addr().unwrap().as_pathname(), Some(&*left));
        b.send(b"").await.unwrap();
        assert_eq!(a.recv(&mut bytes).await.unwrap(), 0);
        let c = UnixDatagram::unbound().unwrap();
        c.send_to(b"c", &left).await.unwrap();
        assert!(a.recv_from(&mut bytes).await.unwrap().1.is_unnamed());
        drop(a);
        assert!(b.send(b"gone").await.is_err());
    });
}

#[test]
fn full_datagram_queue_waits_for_the_receiver() {
    let directory = Directory::new("full");
    let path = directory.0.join("receiver");
    let receiver = UnixDatagram::bind(&path).unwrap();
    let sender = UnixDatagram::unbound().unwrap();
    let ex = LocalExecutor::new();
    ex.run_until(timeout(LIMIT, async {
        // An unconnected sender gets no event when the queue drains.
        let mut sent = 0u32;
        while let Ok(result) = timeout(
            Duration::from_millis(50),
            sender.send_to(&sent.to_be_bytes(), &path),
        )
        .await
        {
            result.unwrap();
            sent += 1;
        }
        assert!(sent > 0);
        let last = sent;
        let blocked = ex.spawn_local(async move {
            sender.send_to(&last.to_be_bytes(), &path).await.unwrap();
        });
        // Every packet arrives once and in order, including the late one.
        for expected in 0..=last {
            let mut bytes = [0; 4];
            assert_eq!(receiver.recv(&mut bytes).await.unwrap(), 4);
            assert_eq!(u32::from_be_bytes(bytes), expected);
        }
        blocked.await.unwrap();
    }))
    .unwrap();
}

/// macOS can report a successful connection whose listener just closed. The
/// socket then never becomes writable, so connect must not wait for that.
#[cfg(unix)]
#[test]
fn unix_connect_finishes_while_its_listener_closes() {
    let path = std::env::temp_dir().join(format!("ritsu-race-{}.sock", std::process::id()));
    LocalExecutor::new().run_until(async {
        for _ in 0..500 {
            let _ = std::fs::remove_file(&path);
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            let closer = std::thread::spawn(move || drop(listener));
            // Success and refusal are both fine. Only a hang is not.
            let _ = timeout(
                Duration::from_secs(5),
                ritsu::io::UnixStream::connect(&path),
            )
            .await
            .expect("connect never finished");
            closer.join().unwrap();
        }
    });
    let _ = std::fs::remove_file(&path);
}

/// A receive that is kept and never polled again, as in a busy task, must not keep a datagram
/// from another one.
#[test]
fn a_receive_that_is_only_kept_does_not_hold_up_another_one() {
    use std::{
        future::Future,
        task::{Context, Waker},
    };
    ritsu::LocalExecutor::new()
        .run_until(ritsu::time::timeout(
            std::time::Duration::from_secs(20),
            async {
                let socket = ritsu::io::UdpSocket::bind(([127, 0, 0, 1], 0).into()).unwrap();
                let address = socket.local_addr().unwrap();
                let (mut one, mut two) = ([0; 1], [0; 1]);
                let mut kept = Box::pin(socket.recv_from(&mut one));
                let mut nobody = Context::from_waker(Waker::noop());
                assert!(kept.as_mut().poll(&mut nobody).is_pending());
                let later = std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    let client = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
                    client.send_to(&[1], address).unwrap();
                });
                assert_eq!(socket.recv_from(&mut two).await.unwrap().0, 1);
                drop(kept);
                later.join().unwrap();
            },
        ))
        .unwrap();
}

/// A full queue of connections makes Linux drop every further attempt.
#[test]
#[cfg(target_os = "linux")]
fn a_silent_address_does_not_hold_up_the_next() {
    within(async {
        let silent = SocketBuilder::new().backlog(0).listen(loopback()).unwrap();
        let address = silent.local_addr().unwrap();
        let _in_the_queue = TcpStream::connect(address).await.unwrap();
        let live = TcpListener::bind(loopback()).unwrap();
        let next = live.local_addr().unwrap();
        // The time for one attempt is longer than the limit of this test.
        let addresses = [address, address, next];
        let stream = TcpStream::connect_any(&addresses, 2 * LIMIT);
        assert_eq!(stream.await.unwrap().peer_addr().unwrap(), next);
    });
}
