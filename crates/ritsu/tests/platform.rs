//! What the documentation says about the operating systems. These tests check the
//! kernel more than Ritsu, so they run on every platform in CI.
use ritsu::{
    future::join,
    io::{TcpListener, TcpStream, UdpSocket},
    time::timeout,
    LocalExecutor,
};
use std::{future::Future, io::ErrorKind, net::SocketAddr, time::Duration};

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(20), future))
        .expect("test timed out")
}
fn loopback() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}
async fn connected() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(loopback()).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).await;
    (client.unwrap(), listener.accept().await.unwrap().0)
}
fn lost(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
    )
}

#[cfg(target_os = "linux")]
#[test]
fn accepted_tcp_preserves_peer_and_descriptor_flags() {
    use rustix::fs::{fcntl_getfl, OFlags};
    use rustix::io::{fcntl_getfd, FdFlags};

    within(async {
        let listener = TcpListener::bind(loopback()).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, peer) = listener.accept().await.unwrap();
        assert_eq!(peer, client.local_addr().unwrap());
        let fd = stream.into_std().unwrap();
        assert!(fcntl_getfl(&fd).unwrap().contains(OFlags::NONBLOCK));
        assert!(fcntl_getfd(&fd).unwrap().contains(FdFlags::CLOEXEC));
    });
}

#[test]
fn a_dropped_listener_resets_connections_it_did_not_accept() {
    within(async {
        let listener = TcpListener::bind(loopback()).unwrap();
        let address = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(address).await.unwrap();
        drop(listener);
        let error = client.read(&mut [0]).await.unwrap_err();
        assert!(lost(error.kind()), "{error:?}");
    });
}

/// Read to the end, or to the error that ends the connection.
async fn rest(mut stream: TcpStream) -> (Vec<u8>, Result<(), ErrorKind>) {
    let mut received = Vec::new();
    let mut buffer = [0; 64];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) => return (received, Ok(())),
            Ok(n) => received.extend_from_slice(&buffer[..n]),
            Err(error) => return (received, Err(error.kind())),
        }
    }
}

/// A connection with input that the near side has not read, and output on its way.
async fn unread() -> (TcpStream, TcpStream) {
    let (mut near, mut far) = connected().await;
    far.write_all(b"unread").await.unwrap();
    // Wait until the bytes are here.
    assert_eq!(near.peek(&mut [0]).await.unwrap(), 1);
    near.write_all(b"answer").await.unwrap();
    (near, far)
}

/// A plain drop with unread input resets the connection. close_gracefully reads the
/// input first, so the peer gets everything and then the end.
#[test]
fn only_a_graceful_close_spares_the_peer_a_reset() {
    within(async {
        let (near, far) = unread().await;
        drop(near);
        let kind = rest(far).await.1.unwrap_err();
        assert!(lost(kind), "{kind:?}");

        let (near, far) = unread().await;
        let end = ritsu::time::now() + Duration::from_secs(10);
        let (closed, received) = join(near.close_gracefully(64, end), rest(far)).await;
        assert_eq!(closed.unwrap(), 6);
        assert_eq!(received, (b"answer".to_vec(), Ok(())));
    });
}

#[test]
fn small_writes_are_collected_by_default() {
    within(async {
        let (near, far) = connected().await;
        assert!(!near.nodelay().unwrap() && !far.nodelay().unwrap());
    });
}

/// The rest of a packet that does not fit is lost. Only Windows says so.
#[test]
fn a_small_buffer_cuts_a_packet() {
    within(async {
        let server = UdpSocket::bind(loopback()).unwrap();
        let client = UdpSocket::bind(loopback()).unwrap();
        let address = server.local_addr().unwrap();
        for packet in [&b"long packet"[..], b"", b"next"] {
            client.send_to(packet, address).await.unwrap();
        }
        let mut buffer = [0; 4];
        let first = server.recv_from(&mut buffer).await;
        if cfg!(windows) {
            assert_eq!(first.unwrap_err().raw_os_error(), Some(10040));
        } else {
            assert_eq!(first.unwrap().0, 4);
        }
        assert_eq!(&buffer, b"long");
        assert_eq!(server.recv_from(&mut buffer).await.unwrap().0, 0);
        assert_eq!(server.recv_from(&mut buffer).await.unwrap().0, 4);
        assert_eq!(&buffer, b"next");
    });
}

#[test]
fn a_connected_datagram_hears_only_its_peer() {
    within(async {
        let [near, peer, stranger] = [(); 3].map(|()| UdpSocket::bind(loopback()).unwrap());
        let address = near.local_addr().unwrap();
        near.connect(peer.local_addr().unwrap()).unwrap();
        stranger.send_to(b"stranger", address).await.unwrap();
        peer.send_to(b"peer", address).await.unwrap();
        let mut buffer = [0; 16];
        assert_eq!(near.recv(&mut buffer).await.unwrap(), 4);
        assert_eq!(&buffer[..4], b"peer");

        // Nobody listens there any more. A later call reports that.
        drop(peer);
        near.send(b"lost").await.unwrap();
        let error = near.recv(&mut buffer).await.unwrap_err();
        let refused = [ErrorKind::ConnectionRefused, ErrorKind::ConnectionReset];
        assert!(refused.contains(&error.kind()), "{error:?}");
    });
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::*;
    use ritsu::io::{UnixListener, UnixStream};
    use std::path::PathBuf;

    /// A socket path, removed on drop.
    struct Place(PathBuf);
    impl Place {
        fn new(name: &str) -> Self {
            let file = format!("ritsu-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(file))
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_path_outlives_its_listener_and_blocks_the_next_one() {
        within(async {
            let place = Place::new("path");
            drop(UnixListener::bind(&place.0).unwrap());
            assert!(place.0.exists());
            let error = UnixListener::bind(&place.0).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::AddrInUse);
            let error = UnixStream::connect(&place.0).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ConnectionRefused);
            std::fs::remove_file(&place.0).unwrap();
            UnixListener::bind(&place.0).unwrap();
        });
    }

    /// No system lets a nonblocking connect wait for a place in the queue. Linux says
    /// so, and macOS answers as if nobody listened.
    #[test]
    fn a_full_queue_fails_a_connect_at_once() {
        within(async {
            let place = Place::new("queue");
            let listener = UnixListener::bind(&place.0).unwrap();
            // Listening again only changes the length of the queue.
            rustix::net::listen(&listener, 1).unwrap();
            let mut waiting = Vec::new();
            let error = loop {
                assert!(waiting.len() < 32, "the queue has no end");
                match UnixStream::connect(&place.0).await {
                    Ok(stream) => waiting.push(stream),
                    Err(error) => break error,
                }
            };
            let expected = match cfg!(target_os = "linux") {
                true => ErrorKind::WouldBlock,
                false => ErrorKind::ConnectionRefused,
            };
            assert_eq!(error.kind(), expected);
            // Accepting makes room.
            listener.accept().await.unwrap();
            UnixStream::connect(&place.0).await.unwrap();
        });
    }

    /// Ending the writing side after the peer has gone is not an error for the caller.
    #[test]
    fn close_write_succeeds_after_the_peer_has_gone() {
        use ritsu::io::AsyncWrite;
        within(async {
            let (mut near, far) = connected().await;
            near.write_all(b"unread").await.unwrap();
            assert_eq!(far.peek(&mut [0]).await.unwrap(), 1);
            drop(far);
            assert!(near.read(&mut [0]).await.is_err());
            near.close_write().await.unwrap();
        });
    }
}
