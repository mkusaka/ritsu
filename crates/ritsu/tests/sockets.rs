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

// Linux runs the native comparison in the strict uring suite.
#[cfg(target_os = "macos")]
#[path = "cases/io_path.rs"]
mod io_path;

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
        listener.set_ttl(41).unwrap();
        assert_eq!(listener.ttl().unwrap(), 41);
        let client = TcpStream::connect(listener.local_addr().unwrap()).await;
        let (client, mut server) = accept_one(&listener, client.unwrap()).await;
        assert_eq!(server.ttl().unwrap(), 41);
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

include!("cases/socket_builder.rs");

mod polling {
    use super::within;
    include!("cases/poll_state.rs");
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
fn unix_accept_rearms_after_each_empty_queue() {
    let directory = Directory::new("rearm");
    let path = directory.0.join("listen");
    let listener = UnixListener::bind(&path).unwrap();
    within(async {
        for _ in 0..2 {
            let mut accept = std::pin::pin!(listener.accept());
            let mut client = None;
            std::future::poll_fn(|cx| {
                let result = accept.as_mut().poll(cx);
                if client.is_none() {
                    assert!(result.is_pending());
                    // Connect after subscription and return Pending without repolling.
                    client = Some(std::os::unix::net::UnixStream::connect(&path).unwrap());
                }
                result
            })
            .await
            .unwrap();
        }
    });
}

#[test]
fn socket_round_trips_preserve_nonblocking_mode_and_endpoints() {
    use rustix::fs::{fcntl_getfl, OFlags};
    use std::net::Shutdown;

    macro_rules! round_trip {
        ($ty:ident, $socket:expr) => {{
            let raw = $socket.into_std().unwrap();
            assert!(fcntl_getfl(&raw).unwrap().contains(OFlags::NONBLOCK));
            raw.set_nonblocking(false).unwrap();
            let duplicate = raw.try_clone().unwrap();
            let socket = $ty::from_std(raw).unwrap();
            assert!(fcntl_getfl(&duplicate).unwrap().contains(OFlags::NONBLOCK));
            assert!(socket.take_error().unwrap().is_none());
            socket.set_recv_buffer_size(8192).unwrap();
            socket.set_send_buffer_size(8192).unwrap();
            assert!(socket.recv_buffer_size().unwrap() > 0);
            assert!(socket.send_buffer_size().unwrap() > 0);
            socket
        }};
    }
    let directory = Directory::new("adopt");
    within(async {
        let udp = round_trip!(UdpSocket, UdpSocket::bind(loopback()).unwrap());
        udp.set_ttl(7).unwrap();
        assert_eq!(udp.ttl().unwrap(), 7);
        let sender = UdpSocket::bind(loopback()).unwrap();
        udp.connect(sender.local_addr().unwrap()).unwrap();
        assert_eq!(udp.peer_addr().unwrap(), sender.local_addr().unwrap());
        sender
            .send_to(b"ab", udp.local_addr().unwrap())
            .await
            .unwrap();
        let mut pair = [0; 2];
        assert_eq!(udp.peek(&mut pair).await.unwrap(), 2);
        assert_eq!(pair, *b"ab");
        assert_eq!(udp.recv(&mut pair).await.unwrap(), 2);
        assert_eq!(pair, *b"ab");

        let path = directory.0.join("listen");
        let listener = round_trip!(UnixListener, UnixListener::bind(&path).unwrap());
        assert!(timeout(Duration::ZERO, listener.accept()).await.is_err());
        let client = UnixStream::connect(&path).await.unwrap();
        let mut peer = round_trip!(UnixStream, listener.accept().await.unwrap());
        client.shutdown(Shutdown::Write).unwrap();
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        let (tx, rx) = UnixDatagram::pair().unwrap();
        let tx = round_trip!(UnixDatagram, tx);
        tx.send(b"x").await.unwrap();
        assert_eq!(rx.recv(&mut [0]).await.unwrap(), 1);
        tx.shutdown(Shutdown::Write).unwrap();
        assert!(tx.send(b"y").await.is_err());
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
