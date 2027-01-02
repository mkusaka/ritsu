use super::*;
use ritsu_http::{proto::ParseError, Event, Monitor, Stage};

#[test]
fn header_limits_refuse_before_dispatch_and_report_the_reason() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    for protocol in [Protocol::Http11, Protocol::H2] {
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let mut config = ServeConfig::default();
        config.connection.limits.header_line = 32;
        let (monitor, mut events) = Monitor::with_events(8);
        config.monitor = monitor.clone();
        let serve = serve_requests(
            listener,
            rt.spawner(),
            config,
            stop.clone(),
            move |io| async move { Ok((io, protocol)) },
            |mut x| async move { x.respond(Response::text(Status::OK, "ok")).await },
        );
        let server = rt.spawner().spawn(serve).ok().unwrap();
        within(async {
            let make = |n| {
                Request::get("http://localhost/")
                    .header("host", "localhost")
                    .header("x-test", "v".repeat(n))
                    .body(Full::new(Bytes::new()))
                    .unwrap()
            };
            if protocol == Protocol::H2 {
                let mut peer = common::connect(addr, &executor).await;
                // 6 bytes for the name; no HTTP/1 colon or whitespace in H2.
                for (n, expected) in [(26, 200), (27, 431), (26, 200)] {
                    let response = peer.send_request(make(n)).await.unwrap();
                    assert_eq!(response.status(), expected);
                    let body = response.into_body().collect().await.unwrap().to_bytes();
                    assert_eq!(body, if expected == 200 { "ok" } else { "" });
                }
                // Each crumb fits the field limit; the one Cookie they join to does not.
                let mut request = make(1);
                for _ in 0..2 {
                    let crumb = "c".repeat(20).parse().unwrap();
                    request.headers_mut().append("cookie", crumb);
                }
                let response = peer.send_request(request).await.unwrap();
                assert_eq!(response.status(), 431);
                response.into_body().collect().await.unwrap();
                assert!(matches!(
                    events.recv().await,
                    Some(Event::HeaderRejected {
                        stream: 3,
                        error: Error::Parse(ParseError::HeaderTooLong),
                        ..
                    })
                ));
            } else {
                let io = TcpStream::connect(addr).await.unwrap();
                let (mut peer, conn) = http1::handshake(Compat::new(io)).await.unwrap();
                executor.execute(async move {
                    let _ = conn.await;
                });
                for (n, expected) in [(24, 200), (25, 431)] {
                    // hyper refuses an HTTP/1.1 send until the connection is ready again.
                    peer.ready().await.unwrap();
                    let response = peer.send_request(make(n)).await.unwrap();
                    assert_eq!(response.status(), expected);
                    response.into_body().collect().await.unwrap();
                }
                assert!(matches!(
                    events.recv().await,
                    Some(Event::Failed {
                        stage: Stage::Head,
                        error: Error::Parse(ParseError::HeaderTooLong),
                        ..
                    })
                ));
            }
            let rejected = if protocol == Protocol::H2 { 2 } else { 1 };
            assert_eq!(monitor.stats().header_limit_rejections, rejected);
            assert_eq!(
                monitor.stats().total_requests,
                if protocol == Protocol::H2 { 2 } else { 1 }
            );
            stop.cancel();
            let report = server.await.unwrap().unwrap();
            assert_eq!(report.failed, u64::from(protocol == Protocol::Http11));
        });
    }
}

#[test]
fn an_over_limit_trailer_is_not_delivered_or_reused_on_a_sibling() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    let (listener, addr) = bind();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    config.connection.limits.trailer_bytes = 8;
    let (monitor, mut events) = Monitor::with_events(8);
    config.monitor = monitor;
    let serve = serve_requests(
        listener,
        rt.spawner(),
        config,
        stop.clone(),
        |io| async move { Ok((io, Protocol::H2)) },
        |mut x| async move {
            x.read_to_end(1024).await?;
            assert!(x.trailers().as_ref().is_none_or(Headers::is_empty));
            x.respond(Response::text(Status::OK, "ok")).await
        },
    );
    let server = rt.spawner().spawn(serve).ok().unwrap();
    within(async {
        let io = TcpStream::connect(addr).await.unwrap();
        let (mut peer, conn) = http2::handshake(executor.clone(), Compat::new(io))
            .await
            .unwrap();
        executor.execute(async move {
            let _ = conn.await;
        });
        for over in [true, false] {
            let mut trailers = hyper::HeaderMap::new();
            if over {
                trailers.insert("x-size", "abc".parse().unwrap());
            }
            let body = futures_util::stream::iter([
                Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"body"))),
                Ok(Frame::trailers(trailers)),
            ]);
            let response = peer
                .send_request(
                    Request::post("http://localhost/")
                        .body(StreamBody::new(body))
                        .unwrap(),
                )
                .await;
            if over {
                assert!(response.is_err());
                assert!(matches!(
                    events.recv().await,
                    Some(Event::HeaderRejected {
                        stream: 1,
                        error: Error::Parse(ParseError::TrailersTooLarge),
                        ..
                    })
                ));
            } else {
                let response = response.unwrap();
                assert_eq!(response.status(), 200);
                assert_eq!(
                    response.into_body().collect().await.unwrap().to_bytes(),
                    "ok"
                );
            }
        }
        stop.cancel();
        let report = server.await.unwrap().unwrap();
        assert_eq!(report.failed, 0);
        assert_eq!(report.panicked_handlers, 0);
        assert!(report.running_handlers.is_empty());
    });
}

#[test]
fn every_head_limit_refuses_its_stream_and_keeps_the_connection() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    let (listener, addr) = bind();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    config.connection.limits.start_line = 32;
    config.connection.limits.headers = 2;
    config.connection.limits.head_bytes = 128;
    let (monitor, mut events) = Monitor::with_events(8);
    config.monitor = monitor.clone();
    let serve = serve_requests(
        listener,
        rt.spawner(),
        config,
        stop.clone(),
        |io| async move { Ok((io, Protocol::H2)) },
        |mut x| async move { x.respond(Response::text(Status::OK, "ok")).await },
    );
    let server = rt.spawner().spawn(serve).ok().unwrap();
    within(async {
        let mut peer = common::connect(addr, &executor).await;
        let long = "p".repeat(40);
        let wide = "v".repeat(120);
        // Path, fields, status and the reported reason.
        type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], u16, Option<ParseError>);
        let cases: [Case; 4] = [
            (&long, &[], 414, Some(ParseError::StartLineTooLong)),
            (
                "",
                &[("a", "1"), ("b", "2"), ("c", "3")],
                431,
                Some(ParseError::TooManyHeaders),
            ),
            ("", &[("a", &wide)], 431, Some(ParseError::HeadTooLarge)),
            ("", &[], 200, None),
        ];
        for (i, (path, fields, status, reason)) in cases.into_iter().enumerate() {
            let mut request = Request::get(format!("http://localhost/{path}"));
            for (name, value) in fields {
                request = request.header(*name, *value);
            }
            let request = request.body(Full::new(Bytes::new())).unwrap();
            let response = peer.send_request(request).await.unwrap();
            assert_eq!(response.status(), status, "case {i}");
            response.into_body().collect().await.unwrap();
            if let Some(reason) = reason {
                let Some(Event::HeaderRejected {
                    error: Error::Parse(seen),
                    ..
                }) = events.recv().await
                else {
                    panic!("case {i}: no rejection event");
                };
                assert_eq!(seen, reason, "case {i}");
            }
        }
        assert_eq!(monitor.stats().header_limit_rejections, 3);
        stop.cancel();
        let report = server.await.unwrap().unwrap();
        assert_eq!((report.failed, report.panicked_handlers), (0, 0));
    });
}

#[test]
fn open_request_heads_past_one_mib_refuse_only_the_new_stream() {
    let rt = Runtime::new(2, 256).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    let (listener, addr) = bind();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    let (monitor, mut events) = Monitor::with_events(8);
    config.monitor = monitor.clone();
    let release = CancellationToken::new();
    let gate = release.clone();
    let serve = serve_requests(
        listener,
        rt.spawner(),
        config,
        stop.clone(),
        |io| async move { Ok((io, Protocol::H2)) },
        move |mut x| {
            let gate = gate.clone();
            async move {
                if x.request().path() == "/hold" {
                    gate.cancelled().await;
                }
                x.respond(Response::text(Status::OK, "ok")).await
            }
        },
    );
    let server = rt.spawner().spawn(serve).ok().unwrap();
    within(async {
        let peer = common::connect(addr, &executor).await;
        // About 56 KiB of fields, so that fewer than 20 heads fit in 1 MiB.
        let large = |path: &str| {
            let mut request = Request::get(format!("http://localhost{path}"));
            for i in 0..7 {
                request = request.header(format!("x-{i}"), "v".repeat(8000));
            }
            request.body(Full::new(Bytes::new())).unwrap()
        };
        let send = |request| {
            let mut peer = peer.clone();
            let (done, reply) = ritsu::channel::bounded(1);
            executor.execute(async move {
                let response = peer.send_request(request).await;
                let _ = done.send(response).await;
            });
            reply
        };
        let mut held = Vec::new();
        let refused = loop {
            let reply = send(large("/hold"));
            let admitted = held.len() + 1;
            common::until("admission or refusal", || {
                monitor.stats().requests == admitted || monitor.stats().header_limit_rejections == 1
            })
            .await;
            if monitor.stats().header_limit_rejections == 1 {
                break reply.recv().await.unwrap();
            }
            held.push(reply);
            assert!(held.len() < 20, "the open heads have no limit");
        };
        assert!(held.len() > 16, "{}", held.len());
        let error = format!("{:?}", refused.unwrap_err());
        assert!(error.contains("REFUSED_STREAM"), "{error}");
        assert!(matches!(
            events.recv().await,
            Some(Event::HeaderRejected {
                error: Error::Http2(code),
                ..
            }) if format!("{code:?}") == "Refused"
        ));
        // The connection and its other streams go on.
        let small = Request::get("http://localhost/")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let response = send(small).recv().await.unwrap().unwrap();
        assert_eq!(response.status(), 200);
        release.cancel();
        for reply in held {
            let response = reply.recv().await.unwrap().unwrap();
            assert_eq!(response.status(), 200);
            response.into_body().collect().await.unwrap();
        }
        // The heads are released, so the refused request now goes through.
        let response = send(large("/")).recv().await.unwrap().unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(monitor.stats().header_limit_rejections, 1);
        stop.cancel();
        let report = server.await.unwrap().unwrap();
        assert_eq!((report.failed, report.panicked_handlers), (0, 0));
    });
}
