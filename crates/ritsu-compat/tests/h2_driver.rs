//! Compile the private driver here, where the released peer is already a dev dependency.
use ritsu_http::{BodyRate, Response, ServeConfig, ServerConfig};
#[path = "../../ritsu-http/src/transport/futures.rs"]
mod transport;

mod common;
use common::bind;
#[path = "common/tls.rs"]
mod tls;

mod native {
    mod counts {
        include!("native/counts.rs");
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod network {
        include!("native/network.rs");
    }
    include!("../../ritsu-http/src/h2/mod.rs");
    use super::{Response, ServeConfig};
    use bytes::Bytes;
    use driver::Driver;
    use hyper::{HeaderMap, Request};
    use mail::Endpoint;
    use ritsu::{sim::Clock, sync::CancellationToken, Runtime};
    use ritsu_http_proto::{Headers, Status};
    use std::{io, pin::Pin, sync::Arc, time::Duration};
    use tokio::io::{duplex, AsyncRead, AsyncWrite, DuplexStream, ReadBuf};

    struct Pipe(DuplexStream);
    impl PollRead for Pipe {
        fn poll_read(
            &mut self,
            _: &mut PollState,
            cx: &mut Context<'_>,
            dst: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            let mut buf = ReadBuf::new(dst);
            Pin::new(&mut self.0)
                .poll_read(cx, &mut buf)
                .map_ok(|_| buf.filled().len())
        }
    }
    impl PollWrite for Pipe {
        fn poll_write(
            &mut self,
            _: &mut PollState,
            cx: &mut Context<'_>,
            src: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.0).poll_write(cx, src)
        }
        fn poll_write_vectored(
            &mut self,
            s: &mut PollState,
            cx: &mut Context<'_>,
            src: &[io::IoSlice<'_>],
        ) -> Poll<io::Result<usize>> {
            self.poll_write(s, cx, &src[0])
        }
        fn poll_flush(&mut self, _: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_flush(cx)
        }
        fn poll_close_write(
            &mut self,
            _: &mut PollState,
            cx: &mut Context<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_shutdown(cx)
        }
    }

    // Two uploads cross the 1 MiB connection grant without exceeding the per-body cap.
    const SIZE: usize = 640 * 1024;
    async fn serve(mut x: Endpoint) -> Result<(), ()> {
        let mut body = Vec::new();
        let mut trailers = Headers::new();
        if x.request.target() == "/echo" {
            let mut buf = [0; 8192];
            loop {
                let n = x.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&buf[..n]);
            }
            trailers = x.trailers().unwrap();
        } else if x.request.target() == "/empty" {
            assert_eq!(x.read(&mut [0]).await?, 0);
        } else if x.request.target() == "/head" {
            body = b"head".to_vec();
        }
        x.respond(Response::new(Status::OK).body(body), trailers)
            .await
    }

    use ritsu_http_proto::h2::hpack::{Block, Decoder};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn reply(mut x: Endpoint) -> Result<(), ()> {
        let mut buf = [0; 8192];
        while x.read(&mut buf).await? != 0 {}
        x.respond(
            // h2spec 6.9.2 needs at least five DATA bytes to shrink the window.
            Response::new(Status::OK).body(b"hello".to_vec()),
            Headers::new(),
        )
        .await
    }

    #[test]
    #[ignore = "started by scripts/h2spec.py"]
    fn h2spec() {
        use ritsu::{
            io::TcpListener,
            time::{sleep, timeout},
        };
        let rt = Runtime::new(1, 128).unwrap();
        rt.block_on(timeout(Duration::from_secs(120), async {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
            println!("READY {}", listener.local_addr().unwrap().port());
            if std::env::var("RITSU_TEST_MODE").as_deref() == Ok("public-prior-knowledge") {
                use ritsu_http::requests::{serve_requests, Protocol};
                serve_requests(
                    listener,
                    rt.spawner(),
                    ServeConfig::default(),
                    CancellationToken::new(),
                    |tcp| async move { Ok((tcp, Protocol::H2)) },
                    |mut x| async move {
                        let mut piece = [0; 8192];
                        while x.read(&mut piece).await? != 0 {}
                        x.respond(Response::new(Status::OK).body(b"hello".to_vec()))
                            .await
                    },
                )
                .await
                .unwrap();
                return;
            }
            use futures_util::{
                future::{select, Either},
                stream::{FuturesUnordered, StreamExt},
            };
            let mut connections = FuturesUnordered::new();
            loop {
                let accept = std::pin::pin!(listener.accept());
                let (socket, _) = if connections.is_empty() {
                    accept.await.unwrap()
                } else {
                    match select(connections.next(), accept).await {
                        Either::Left(_) => continue,
                        Either::Right((result, _)) => result.unwrap(),
                    }
                };
                if std::env::var("RITSU_TEST_MODE").as_deref() != Ok("prior-knowledge") {
                    continue;
                }
                let driver = Driver::new(socket, rt.spawner(), Arc::default(), 1).unwrap();
                let clock = Clock::default();
                let ticker = clock.clone();
                let timer = rt
                    .spawn(async move {
                        loop {
                            sleep(Duration::from_millis(10)).await;
                            ticker.advance(10);
                        }
                    })
                    .unwrap();
                let run = driver.run(
                    clock,
                    CancellationToken::new(),
                    ServeConfig::default(),
                    Arc::new(reply),
                );
                connections.push(async move {
                    let (_, live) = timeout(Duration::from_secs(8), run).await.unwrap();
                    assert_eq!(live, 0);
                    drop(timer);
                });
            }
        }))
        .unwrap();
    }

    fn script(fatal: bool) -> Vec<u8> {
        let mut wire = frame::PREFACE.to_vec();
        let mut push = |ty, flags, id: u8, data: &[u8]| {
            wire.extend([0, 0, data.len() as u8, ty, flags, 0, 0, 0, id]);
            wire.extend(data);
        };
        push(4, 0, 0, &[]);
        if fatal {
            push(0, 1, 0, b"bad");
        } else {
            // Missing :method must not prevent dispatch on stream 3.
            push(1, 5, 1, b"\x86\x84\x01\x01x");
        }
        push(1, 4, 3, b"\x83\x86\x04\x05/echo\x01\x01x");
        push(0, 0, 3, b"body");
        push(1, 5, 3, b"\x00\x05x-end\x03yes");
        wire
    }

    #[derive(Default, Debug, PartialEq)]
    struct Trace {
        status: Vec<u8>,
        body: Vec<u8>,
        trailers: Vec<(Vec<u8>, Vec<u8>)>,
        reset: Option<(u32, u32)>,
        goaway: Vec<(u32, u32)>,
        ends: usize,
    }
    async fn trace(mut io: DuplexStream, stop: CancellationToken, response_id: u32) -> Trace {
        let mut t = Trace::default();
        let mut decoder = Decoder::default();
        let mut header = [0; 9];
        let word = |b: &[u8]| u32::from_be_bytes(b[..4].try_into().unwrap());
        while io.read(&mut header[..1]).await.unwrap() != 0 {
            io.read_exact(&mut header[1..]).await.unwrap();
            let mut b = vec![0; (word(&header) >> 8) as usize];
            io.read_exact(&mut b).await.unwrap();
            let id = word(&header[5..]);
            match header[3] {
                0 | 1 => {
                    assert_eq!(id, response_id);
                    if header[3] == 0 {
                        t.body.extend(b);
                    } else {
                        assert_ne!(header[4] & 4, 0, "small scripted field block");
                        let head = t.status.is_empty();
                        for f in decoder
                            .decode(if head { Block::Head } else { Block::Trailers }, &b)
                            .unwrap()
                        {
                            if !head {
                                t.trailers.push((f.name, f.value));
                            } else if f.name == b":status" {
                                t.status = f.value;
                            }
                        }
                    }
                    if header[4] & 1 != 0 {
                        t.ends += 1;
                        stop.cancel();
                    }
                }
                3 => assert!(t.reset.replace((id, word(&b))).is_none()),
                7 => t.goaway.push((word(&b), word(&b[4..]))),
                4 | 8 => (),
                ty => panic!("unexpected frame {ty}"),
            }
        }
        t
    }

    async fn reference(io: DuplexStream, stop: CancellationToken, fatal: bool) {
        let mut server = h2::server::handshake(io).await.unwrap();
        if fatal {
            assert_eq!(
                server.accept().await.unwrap().unwrap_err().reason(),
                Some(h2::Reason::PROTOCOL_ERROR)
            );
            return;
        }
        let (req, mut reply) = server.accept().await.unwrap().unwrap();
        assert_eq!(req.uri().path(), "/echo");
        let mut recv = req.into_body();
        let mut body = Vec::new();
        while let Some(data) = recv.data().await {
            body.extend_from_slice(&data.unwrap());
        }
        let trailers = recv.trailers().await.unwrap().unwrap();
        let mut send = reply
            .send_response(hyper::Response::new(()), false)
            .unwrap();
        send.send_data(body.into(), false).unwrap();
        send.send_trailers(trailers).unwrap();
        let mut shutdown = std::pin::pin!(stop.cancelled());
        std::future::poll_fn(|cx| {
            if std::future::Future::poll(shutdown.as_mut(), cx).is_ready() {
                server.abrupt_shutdown(h2::Reason::NO_ERROR);
            }
            server.poll_closed(cx)
        })
        .await
        .unwrap();
    }

    #[test]
    fn skipped_id_is_closed_not_a_second_request() {
        let rt = Runtime::new(1, 32).unwrap();
        rt.block_on(ritsu::time::timeout(Duration::from_secs(5), async {
            let mut wire = frame::PREFACE.to_vec();
            wire.extend([0, 0, 0, 4, 0, 0, 0, 0, 0]);
            for id in [5, 3] {
                wire.extend([0, 0, 6, 1, 5, 0, 0, 0, id]);
                wire.extend(b"\x82\x86\x84\x01\x01x");
            }
            let (mut client, server) = duplex(4096);
            client.write_all(&wire).await.unwrap();
            let mut peer = h2::server::handshake(server).await.unwrap();
            let err = peer.accept().await.unwrap().unwrap_err();
            assert_eq!(err.reason(), Some(h2::Reason::PROTOCOL_ERROR));
            drop(peer);
            let stop = CancellationToken::new();
            assert_eq!(trace(client, stop.clone(), 5).await.goaway, [(5, 1)]);

            let (mut client, server) = duplex(4096);
            client.write_all(&wire).await.unwrap();
            let d = Driver::new(Pipe(server), rt.spawner(), Arc::default(), 1).unwrap();
            let task = rt
                .spawn(d.run(
                    Clock::default(),
                    stop.clone(),
                    ServeConfig::default(),
                    Arc::new(reply),
                ))
                .unwrap();
            assert_eq!(
                trace(client, stop, 5).await,
                Trace {
                    status: b"200".to_vec(),
                    body: b"hello".to_vec(),
                    ends: 1,
                    goaway: vec![(5, 0)],
                    ..Trace::default()
                }
            );
            assert_eq!(task.await.unwrap(), (Ok(()), 0));
        }))
        .unwrap();
    }

    #[test]
    fn same_wire_same_semantics() {
        let rt = Runtime::new(1, 32).unwrap();
        rt.block_on(ritsu::time::timeout(Duration::from_secs(5), async {
            for fatal in [false, true] {
                let wire = script(fatal);
                let (mut client, server) = duplex(4096);
                client.write_all(&wire).await.unwrap();
                let stop = CancellationToken::new();
                let task = rt.spawn(reference(server, stop.clone(), fatal)).unwrap();
                let peer = trace(client, stop, 3).await;
                task.await.unwrap();
                let (mut client, server) = duplex(4096);
                client.write_all(&wire).await.unwrap();
                let stop = CancellationToken::new();
                let d = Driver::new(Pipe(server), rt.spawner(), Arc::default(), 1).unwrap();
                let task = rt
                    .spawn(d.run(
                        Clock::default(),
                        stop.clone(),
                        ServeConfig::default(),
                        Arc::new(serve),
                    ))
                    .unwrap();
                let ours = trace(client, stop, 3).await;
                assert_eq!(
                    task.await.unwrap(),
                    (if fatal { Err(Error::Protocol) } else { Ok(()) }, 0)
                );
                assert_eq!(ours, peer);
                let expected = if fatal {
                    Trace {
                        goaway: vec![(0, 1)],
                        ..Trace::default()
                    }
                } else {
                    Trace {
                        status: b"200".to_vec(),
                        body: b"body".to_vec(),
                        trailers: vec![(b"x-end".to_vec(), b"yes".to_vec())],
                        reset: Some((1, 1)),
                        goaway: vec![(3, 0)],
                        ends: 1,
                    }
                };
                assert_eq!(ours, expected);
            }
        }))
        .unwrap();
    }

    #[test]
    fn released_client() {
        let rt = Runtime::new(1, 256).unwrap();
        let (client, server) = duplex(4096);
        let stop = CancellationToken::new();
        let d = Driver::new(Pipe(server), rt.spawner(), Arc::default(), 1).unwrap();
        let started = CancellationToken::new();
        let signal = started.clone();
        let handler = Arc::new(move |x: Endpoint| {
            signal.cancel();
            serve(x)
        });
        let task = rt
            .spawn(d.run(
                Clock::default(),
                stop.clone(),
                ServeConfig::default(),
                handler,
            ))
            .unwrap();
        rt.block_on(ritsu::time::timeout(Duration::from_secs(10), async {
            let (mut tx, conn) = h2::client::handshake(client).await.unwrap();
            let connection = rt.spawn(conn).unwrap();
            let mut pending = vec![];
            for i in 0..32 {
                tx = tx.ready().await.unwrap();
                let path = match i {
                    0 | 1 | 4 => "echo",
                    2 => "head",
                    3 => "early",
                    _ => "empty",
                };
                let req = Request::builder()
                    .method(if i == 2 { "HEAD" } else { "POST" })
                    .uri(format!("https://x/{path}"))
                    .body(())
                    .unwrap();
                let (response, mut send) = tx.send_request(req, i == 2).unwrap();
                if i == 0 {
                    started.cancelled().await;
                    send.send_reset(h2::Reason::CANCEL);
                    assert_eq!(
                        response.await.unwrap_err().reason(),
                        Some(h2::Reason::CANCEL)
                    );
                } else {
                    pending.push((response, send));
                }
            }
            for (_, send) in &mut pending[4..] {
                send.send_data(Bytes::new(), true).unwrap();
            }
            let mut readers = rt.spawner().join_set();
            for (i, (response, mut send)) in pending.into_iter().enumerate() {
                let echo = i == 0 || i == 3;
                let mut trailers = HeaderMap::new();
                let mut payload = Bytes::new();
                if echo {
                    payload = Bytes::from((0..SIZE).map(|n| (n + i) as u8).collect::<Vec<_>>());
                    send.send_data(payload.clone(), false).unwrap();
                    trailers.insert("x-end", "yes".parse().unwrap());
                    send.send_trailers(trailers.clone()).unwrap();
                }
                // A sibling may hold the entire downstream connection window.
                readers
                    .spawn(async move {
                        let response = response.await.unwrap();
                        assert_eq!(response.status(), 200);
                        if i == 1 {
                            assert_eq!(response.headers()["content-length"], "4");
                        }
                        let mut recv = response.into_body();
                        let mut got = vec![];
                        while let Some(data) = recv.data().await {
                            let data = data.unwrap();
                            got.extend_from_slice(&data);
                            recv.flow_control().release_capacity(data.len()).unwrap();
                        }
                        if echo {
                            assert_eq!(got, payload);
                            assert_eq!(recv.trailers().await.unwrap().unwrap(), trailers);
                        } else {
                            assert!(got.is_empty());
                        }
                        if i == 2 {
                            assert_eq!(
                                std::future::poll_fn(|cx| send.poll_reset(cx))
                                    .await
                                    .unwrap(),
                                h2::Reason::NO_ERROR
                            );
                        }
                    })
                    .unwrap();
            }
            while let Some((_, result)) = readers.join_next().await {
                result.unwrap();
            }
            stop.cancel();
            assert_eq!(task.await.unwrap(), (Ok(()), 0));
            connection.await.unwrap().unwrap();
            assert!(tx.ready().await.is_err());
        }))
        .unwrap();
    }
}
