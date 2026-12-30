//! Exercise the exported facade, not a copy of the private driver.
mod common;
#[path = "common/tls_requests.rs"]
mod tls_requests;
#[path = "common/tls.rs"]
mod tls;
use bytes::Bytes;
use common::{bind, open, within};
use http_body_util::{BodyExt, Full};
use hyper::{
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
use ritsu_http_replay::{
    proto::{Headers, Method, Status},
    requests::{serve_requests, Protocol, RequestExchange},
    Error, Response, ServeConfig,
};

async fn echo(mut x: RequestExchange) -> Result<(), Error> {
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

#[test]
fn the_configured_body_limit_applies_to_both_protocols() {
    const LIMIT: usize = 2 << 20;
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    for protocol in [Protocol::H2, Protocol::Http11] {
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let setup = move |io| async move { Ok((io, protocol)) };
        let count = |mut x: RequestExchange| async move {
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
