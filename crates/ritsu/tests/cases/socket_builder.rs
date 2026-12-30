#[test]
fn a_backlog_above_the_signed_range_still_accepts_connections() {
    within(async {
        let listener = SocketBuilder::new()
            .backlog(u32::MAX)
            .listen(loopback())
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let first = TcpStream::connect(addr).await.unwrap();
        let second = TcpStream::connect(addr).await.unwrap();
        accept_one(&listener, first).await;
        accept_one(&listener, second).await;
    });
}

#[test]
fn capped_vectors_leave_both_directions_ready() {
    use std::io::{IoSlice, IoSliceMut};
    within(async {
        let listener = SocketBuilder::new().listen(loopback()).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut a, mut b) = accept_one(&listener, client).await;
        // Register both sockets and let the initial writable events arrive.
        for socket in [&mut a, &mut b] {
            assert!(timeout(Duration::from_millis(10), socket.read(&mut [0]))
                .await
                .is_err());
        }
        let data = [7; 2000];
        let parts: Vec<_> = data.chunks(1).map(IoSlice::new).collect();
        let n = a.split().1.write_vectored(&parts).await.unwrap();
        assert!((1..data.len()).contains(&n));
        // Check before the driver can supply a second writable edge.
        let next = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(std::pin::pin!(a.write(&data[n..])).poll(cx))
        })
        .await;
        let std::task::Poll::Ready(Ok(m)) = next else {
            panic!("a capped write cleared readiness: {next:?}");
        };
        a.write_all(&data[n + m..]).await.unwrap();
        let mut bytes = [0; 2000];
        let mut parts: Vec<_> = bytes.chunks_mut(1).map(IoSliceMut::new).collect();
        let n = b.split().0.read_vectored(&mut parts).await.unwrap();
        assert!((1..data.len()).contains(&n));
        b.read_exact(&mut bytes[n..]).await.unwrap();
        assert_eq!(bytes, data);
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
        assert!(rustix::fs::fcntl_getfl(&client)
            .unwrap()
            .contains(rustix::fs::OFlags::NONBLOCK));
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
