//! Exercise the exported facade, not a copy of the private driver.
mod common;
#[path = "common/request_headers.rs"]
mod request_headers;
#[path = "common/request_supervision.rs"]
mod supervision;
#[path = "common/tls.rs"]
mod tls;
#[path = "common/tls_requests.rs"]
mod tls_requests;
use bytes::Bytes;
use common::{bind, open, within};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::{
    body::{Frame, Incoming},
    client::conn::{http1, http2},
    rt::Executor,
    Request, Version,
};
use ritsu::{
    future::join,
    io::{PollRead, PollWrite, TcpStream},
    sync::CancellationToken,
    Runtime,
};
use ritsu_compat::{Compat, HyperExecutor};
use ritsu_http::{
    proto::{Headers, Method, Status},
    requests::{serve_requests, Protocol, RequestExchange},
    Error, Phase, Response, ServeConfig,
};

async fn echo<S: PollRead + PollWrite>(mut x: RequestExchange<S>) -> Result<(), Error> {
    let r = x.request();
    assert_eq!(r.method, &Method::Post);
    assert_eq!(r.authority, "localhost");
    assert_eq!(r.query(), Some("a=b"));
    let mut headers = Headers::new();
    headers.append("x-protocol", format!("{:?}", r.protocol))?;
    match r.path() {
        "/limited" => {
            x.read_to_end(3).await?;
            panic!("accepted excess bytes");
        }
        "/limited-piece" => {
            x.limit_body(3);
            x.read_chunk().await?;
            panic!("accepted excess bytes");
        }
        "/pieces" => {
            let mut chunks = Vec::new();
            loop {
                let chunk = x.read_chunk().await?;
                if chunk.is_empty() {
                    break;
                }
                chunks.push(chunk);
            }
            x.start(Status::OK, headers, Some(1 << 20)).await?;
            for chunk in chunks {
                x.write_owned(chunk.into()).await?;
            }
            return x.finish().await;
        }
        "/early" => return x.respond(Response::new(Status::NOT_FOUND)).await,
        "/bidi" => {
            let mut buf = [0; 4096];
            let mut n = x.read(&mut buf).await?;
            x.start(Status::OK, headers, None).await?;
            while n != 0 {
                x.write(&buf[..n]).await?;
                n = x.read(&mut buf).await?;
            }
            let trailers = Headers::from_pairs([("grpc-status", "0")])?;
            return x.finish_with_trailers(&trailers).await;
        }
        "/drain" => x.shutdown_token().cancelled().await,
        "/trailers" | "/echo" => (),
        _ => panic!("unexpected path"),
    }
    let trailers = r.path() == "/trailers";
    let body = x.read_to_end(16384).await?;
    x.start(Status::OK, headers, None).await?;
    x.write(&body).await?;
    if trailers {
        let mut last = Headers::new();
        last.append("x-end", "yes")?;
        x.finish_with_trailers(&last).await
    } else {
        x.finish().await
    }
}

async fn exercise<S: PollRead + PollWrite + Unpin + 'static>(
    io: S,
    protocol: Protocol,
    executor: &HyperExecutor,
    path: &str,
    status: u16,
) {
    let body = if path == "pieces" {
        Bytes::from((0..1 << 20).map(|i| (i % 251) as u8).collect::<Vec<_>>())
    } else {
        Bytes::from(vec![42; 9000])
    };
    let req = Request::post(format!("https://localhost/{path}?a=b"))
        .header("host", "localhost")
        .body(Full::new(body.clone()))
        .unwrap();
    let response = if protocol == Protocol::H2 {
        open(io, executor).await.send_request(req).await.unwrap()
    } else {
        let (mut sender, conn) = http1::handshake(Compat::new(io)).await.unwrap();
        executor.execute(async move {
            let _ = conn.await;
        });
        sender.send_request(req).await.unwrap()
    };
    assert_eq!(
        response.version(),
        if protocol == Protocol::H2 {
            Version::HTTP_2
        } else {
            Version::HTTP_11
        }
    );
    assert_eq!(response.status(), status);
    let date = response.headers()["date"].to_str().unwrap();
    assert!(date.len() == 29 && date.ends_with(" GMT"), "{date}");
    if status == 200 {
        assert_eq!(response.headers()["x-protocol"], format!("{protocol:?}"));
        let received = response.into_body().collect().await.unwrap();
        if path == "trailers" {
            assert_eq!(received.trailers().unwrap()["x-end"], "yes");
        }
        assert_eq!(received.to_bytes(), body);
    }
}

#[test]
fn same_service_tls_h2_http11_and_absent_alpn() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    let ca = tls::Authority::new();
    let acceptor = tls::acceptor(&ca, &["h2", "http/1.1"]);
    let (listener, addr) = bind();
    let stop = CancellationToken::new();
    let setup = move |io| {
        let acceptor = acceptor.clone();
        async move {
            let io = acceptor.accept(io).await?;
            let protocol = Protocol::alpn(io.alpn_protocol())?;
            Ok((io, protocol))
        }
    };
    let mut config = ServeConfig::default();
    config.max_connections = 2;
    let monitor = config.monitor.clone();
    let server = rt
        .spawner()
        .spawn(serve_requests(
            listener,
            rt.spawner(),
            config,
            stop.clone(),
            setup,
            echo,
        ))
        .ok()
        .unwrap();
    within(async {
        for offers in [&["h2", "http/1.1"][..], &["http/1.1"], &[]] {
            let io = TcpStream::connect(addr).await.unwrap();
            let io = tls::connector(&ca, offers)
                .connect(tls::name("localhost"), io)
                .await
                .unwrap();
            assert_eq!(io.alpn_protocol(), offers.first().map(|v| v.as_bytes()));
            let protocol = if offers.first() == Some(&"h2") {
                Protocol::H2
            } else {
                Protocol::Http11
            };
            exercise(io, protocol, &executor, "echo", 200).await;
        }
        let drain = async |offer: &'static str, protocol| {
            let io = TcpStream::connect(addr).await.unwrap();
            let io = tls::connector(&ca, &[offer])
                .connect(tls::name("localhost"), io)
                .await
                .unwrap();
            exercise(io, protocol, &executor, "drain", 200).await;
        };
        let clients = join(
            drain("http/1.1", Protocol::Http11),
            drain("h2", Protocol::H2),
        );
        join(clients, async {
            common::until("both handlers active", || monitor.stats().requests == 2).await;
            assert_eq!(monitor.stats().connections, 2);
            stop.cancel();
        })
        .await;
        let report = server.await.unwrap().unwrap();
        assert_eq!(monitor.stats().requests, 0);
        assert_eq!(monitor.stats().connections, 0);
        assert_eq!(report.accepted, 5);
        assert_eq!((report.failed, monitor.stats().failed), (0, 0));
        assert_eq!(report.aborted, 0);
        assert!(report.running.is_empty());
    });
    assert!(Protocol::alpn(Some(b"h2c")).is_err());
}

#[test]
fn same_service_h2c_and_http11_limits_and_early_reply() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    for protocol in [Protocol::H2, Protocol::Http11] {
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let setup = move |io| async move { Ok((io, protocol)) };
        let server = rt
            .spawner()
            .spawn(serve_requests(
                listener,
                rt.spawner(),
                ServeConfig::default(),
                stop.clone(),
                setup,
                echo,
            ))
            .ok()
            .unwrap();
        within(async {
            for (path, status) in [
                ("echo", 200),
                ("limited", 413),
                ("limited-piece", 413),
                ("pieces", 200),
                ("early", 404),
                ("trailers", 200),
            ] {
                exercise(
                    TcpStream::connect(addr).await.unwrap(),
                    protocol,
                    &executor,
                    path,
                    status,
                )
                .await;
            }
            stop.cancel();
            let report = server.await.unwrap().unwrap();
            assert_eq!(report.accepted, 6);
            if protocol == Protocol::H2 {
                // The clients left after their answers.
                assert_eq!(report.failed, 0);
            }
            assert_eq!(report.aborted, 0);
            assert!(report.running.is_empty());
        });
    }
}

async fn record(body: &mut Incoming, expected: &[u8]) {
    let mut got = Vec::new();
    while got.len() < expected.len() {
        let frame = body.frame().await.unwrap().unwrap();
        got.extend_from_slice(frame.into_data().unwrap().as_ref());
    }
    assert_eq!(got, expected);
}

#[test]
fn live_upload_and_download_alternate_before_request_eof() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    for protocol in [Protocol::Http11, Protocol::H2] {
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let serve = serve_requests(
            listener,
            rt.spawner(),
            ServeConfig::default(),
            stop.clone(),
            move |io| async move { Ok((io, protocol)) },
            echo,
        );
        let server = rt.spawner().spawn(serve).ok().unwrap();
        within(async {
            let (send, recv) = ritsu::channel::bounded(1);
            let records = futures_util::stream::unfold(recv, |recv| async move {
                recv.recv()
                    .await
                    .ok()
                    .map(|bytes| (Ok::<_, std::io::Error>(Frame::data(bytes)), recv))
            });
            let req = Request::post("http://localhost/bidi?a=b")
                .header("host", "localhost")
                .header("te", "trailers")
                .body(StreamBody::new(Box::pin(records)))
                .unwrap();
            // The next record is not sent until the preceding echo is read.
            let first = Bytes::from_static(b"\x00\x00\x00\x00\x03one");
            send.send(first.clone()).await.unwrap();
            let io = TcpStream::connect(addr).await.unwrap();
            let response = if protocol == Protocol::H2 {
                let (mut sender, conn) = http2::handshake(executor.clone(), Compat::new(io))
                    .await
                    .unwrap();
                executor.execute(async move {
                    let _ = conn.await;
                });
                sender.send_request(req).await.unwrap()
            } else {
                let (mut sender, conn) = http1::handshake(Compat::new(io)).await.unwrap();
                executor.execute(async move {
                    let _ = conn.await;
                });
                sender.send_request(req).await.unwrap()
            };
            assert_eq!(response.status(), 200);
            let mut body = response.into_body();
            record(&mut body, &first).await;
            let mut next = vec![b'x'; 96 * 1024 + 5];
            next[0] = 0;
            next[1..5].copy_from_slice(&(96u32 * 1024).to_be_bytes());
            let next = Bytes::from(next);
            send.send(next.clone()).await.unwrap();
            record(&mut body, &next).await;
            drop(send);
            let last = body
                .frame()
                .await
                .unwrap()
                .unwrap()
                .into_trailers()
                .unwrap();
            assert_eq!(last["grpc-status"], "0");
            assert!(body.frame().await.is_none());
            stop.cancel();
            let report = server.await.unwrap().unwrap();
            assert_eq!((report.accepted, report.failed, report.aborted), (1, 0, 0));
        });
    }
}

#[test]
fn http2_body_read_uses_the_configured_total_before_the_stall_limit() {
    use std::time::Duration;

    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    let (listener, addr) = bind();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    config.connection.body_total_timeout = Duration::from_millis(50);
    let serve = serve_requests(
        listener,
        rt.spawner(),
        config,
        stop.clone(),
        |io| async move { Ok((io, Protocol::H2)) },
        |mut x| async move {
            assert!(matches!(
                x.read_chunk().await,
                Err(Error::Timeout(Phase::Body))
            ));
            assert!(matches!(
                x.read(&mut [0; 1]).await,
                Err(Error::InvalidState(_))
            ));
            Ok(())
        },
    );
    let server = rt.spawner().spawn(serve).ok().unwrap();
    within(async {
        let io = TcpStream::connect(addr).await.unwrap();
        let (mut sender, conn) = http2::handshake(executor.clone(), Compat::new(io))
            .await
            .unwrap();
        executor.execute(async move {
            let _ = conn.await;
        });
        let pending = futures_util::stream::pending::<Result<Frame<Bytes>, std::io::Error>>();
        let request = Request::post("http://localhost/")
            .body(StreamBody::new(pending))
            .unwrap();
        let response = sender.send_request(request).await.unwrap();
        assert_eq!(response.status(), 408);
        assert!(response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .is_empty());
        stop.cancel();
        let report = server.await.unwrap().unwrap();
        assert_eq!((report.accepted, report.failed, report.aborted), (1, 0, 0));
    });
}

#[test]
fn one_request_cut_still_delivers_the_last_reply() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    for protocol in [Protocol::Http11, Protocol::H2] {
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let mut config = ServeConfig::default();
        config.max_requests_per_connection = std::num::NonZeroU64::new(1);
        let monitor = config.monitor.clone();
        let serve = serve_requests(
            listener,
            rt.spawner(),
            config,
            stop.clone(),
            move |io| async move { Ok((io, protocol)) },
            |mut x| async move { x.respond(Response::text(Status::OK, "last")).await },
        );
        let server = rt.spawner().spawn(serve).ok().unwrap();
        within(async {
            let io = TcpStream::connect(addr).await.unwrap();
            let make_request = || {
                Request::get("http://localhost/")
                    .header("host", "localhost")
                    .body(Full::new(Bytes::new()))
                    .unwrap()
            };
            if protocol == Protocol::H2 {
                let (mut sender, conn) = http2::handshake(executor.clone(), Compat::new(io))
                    .await
                    .unwrap();
                executor.execute(async move {
                    let _ = conn.await;
                });
                let r = sender.send_request(make_request()).await.unwrap();
                assert_eq!(r.into_body().collect().await.unwrap().to_bytes(), "last");
                assert!(sender.send_request(make_request()).await.is_err());
            } else {
                let (mut sender, conn) = http1::handshake(Compat::new(io)).await.unwrap();
                executor.execute(async move {
                    let _ = conn.await;
                });
                let r = sender.send_request(make_request()).await.unwrap();
                assert_eq!(r.headers()["connection"], "close");
                assert_eq!(r.into_body().collect().await.unwrap().to_bytes(), "last");
                assert!(sender.send_request(make_request()).await.is_err());
            }
            stop.cancel();
            let report = server.await.unwrap().unwrap();
            assert_eq!(monitor.stats().total_requests, 1);
            assert_eq!((report.accepted, report.failed, report.aborted), (1, 0, 0));
        });
    }
}

#[test]
fn the_configured_body_limit_applies_to_both_protocols() {
    const LIMIT: usize = 2 << 20;
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    for protocol in [Protocol::H2, Protocol::Http11] {
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let setup = move |io| async move { Ok((io, protocol)) };
        let count = |mut x: RequestExchange<TcpStream>| async move {
            let mut n = 0;
            loop {
                let chunk = x.read_chunk().await?;
                if chunk.is_empty() {
                    break;
                }
                n += chunk.len();
            }
            x.respond(Response::new(Status::OK).body(n.to_string()))
                .await
        };
        let mut config = ServeConfig::default();
        config.connection.max_body_bytes = Some(LIMIT as u64);
        let server = serve_requests(listener, rt.spawner(), config, stop.clone(), setup, count);
        let server = rt.spawner().spawn(server).ok().unwrap();
        within(async {
            for (size, status) in [(LIMIT, 200), (LIMIT + 1, 413)] {
                // Without a declared length, only the reader can find the excess.
                let body = Full::new(Bytes::from(vec![7; size])).map_frame(|f| f);
                let request = Request::post("http://localhost/")
                    .header("host", "localhost")
                    .body(body)
                    .unwrap();
                let io = TcpStream::connect(addr).await.unwrap();
                let response = if protocol == Protocol::H2 {
                    let (mut sender, conn) = http2::handshake(executor.clone(), Compat::new(io))
                        .await
                        .unwrap();
                    executor.execute(async move {
                        let _ = conn.await;
                    });
                    sender.send_request(request).await
                } else {
                    let (mut sender, conn) = http1::handshake(Compat::new(io)).await.unwrap();
                    executor.execute(async move {
                        let _ = conn.await;
                    });
                    sender.send_request(request).await
                };
                let response = response.unwrap();
                assert_eq!(response.status(), status, "{protocol:?} {size}");
                if status == 200 {
                    let body = response.into_body().collect().await.unwrap();
                    assert_eq!(body.to_bytes(), size.to_string());
                }
            }
            stop.cancel();
            server.await.unwrap().unwrap();
        });
    }
}
