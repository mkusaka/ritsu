//! HTTP/2 of hyper over TLS with ALPN, between Ritsu's client and server.
mod common;
#[path = "common/tls.rs"]
mod tls;
use bytes::Bytes;
use common::*;
use http_body_util::{BodyExt, Empty, Full};
use hyper::{
    body::{Body, Frame, Incoming},
    client, header,
    rt::Executor,
    server,
    service::service_fn,
    Request, Response, Version,
};
use ritsu::{
    future::{either, join, Either},
    io::TcpStream,
    time::sleep,
    Runtime,
};
use ritsu_compat::{Compat, HyperExecutor, HyperTimer};
use std::{
    convert::Infallible,
    future::pending,
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};
use tls::{acceptor, connector, name, secure, Authority, End, Secure};

/// Answer one connection in the protocol that ALPN selected.
async fn serve(stream: Secure, executor: &HyperExecutor) -> hyper::Result<()> {
    let version = async |request: Request<Incoming>| {
        let text = format!("{:?}", request.version());
        Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(text))))
    };
    if stream.alpn_protocol() == Some(b"h2") {
        builder(executor)
            .serve_connection(Compat::new(stream), service_fn(version))
            .await
    } else {
        server::conn::http1::Builder::new()
            .timer(HyperTimer)
            .serve_connection(Compat::new(stream), service_fn(version))
            .await
    }
}

/// Ask with the protocol that ALPN selected, and return the version that the
/// server saw.
async fn ask(stream: Secure, executor: &HyperExecutor) -> Bytes {
    let request = Request::get("https://localhost/").header(header::HOST, "localhost");
    let request = request.body(Empty::<Bytes>::new()).unwrap();
    let response = if stream.alpn_protocol() == Some(b"h2") {
        let (mut sender, connection) = client::conn::http2::Builder::new(executor.clone())
            .timer(HyperTimer)
            .handshake(Compat::new(stream))
            .await
            .unwrap();
        executor.execute(async move { connection.await.unwrap() });
        sender.send_request(request).await.unwrap()
    } else {
        let (mut sender, connection) = client::conn::http1::handshake(Compat::new(stream))
            .await
            .unwrap();
        executor.execute(async move { connection.await.unwrap() });
        sender.send_request(request).await.unwrap()
    };
    response.into_body().collect().await.unwrap().to_bytes()
}

#[test]
fn alpn_selects_the_version() {
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let ca = Authority::new();
    within(async {
        let (listener, addr) = bind();
        for (offered, spoken, expected) in [
            (&["h2", "http/1.1"][..], &["h2", "http/1.1"][..], "HTTP/2.0"),
            (&["h2", "http/1.1"], &["http/1.1"], "HTTP/1.1"),
            (&["http/1.1"], &["h2", "http/1.1"], "HTTP/1.1"),
            // Neither side insists on a protocol without an offer.
            (&[], &["h2", "http/1.1"], "HTTP/1.1"),
        ] {
            let server = async {
                let (stream, _) = listener.accept().await.unwrap();
                let stream = acceptor(&ca, spoken).accept(stream).await.unwrap();
                // The client leaves as soon as it has the answer, which it checks. The last
                // write of the server can then fail.
                let _ = serve(stream, &executor).await;
            };
            let client = async {
                let stream = TcpStream::connect(addr).await.unwrap();
                let connector = connector(&ca, offered);
                let stream = connector.connect(name("localhost"), stream).await.unwrap();
                ask(stream, &executor).await
            };
            assert_eq!(join(server, client).await.1, expected);
        }
        // Without a common protocol no connection comes about.
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            acceptor(&ca, &["http/1.1"]).accept(stream).await
        };
        let client = async {
            let stream = TcpStream::connect(addr).await.unwrap();
            let connector = connector(&ca, &["h2"]);
            connector.connect(name("localhost"), stream).await
        };
        let (server, client) = join(server, client).await;
        assert_eq!(server.unwrap_err().kind(), io::ErrorKind::InvalidData);
        let error = client.unwrap_err().to_string();
        assert!(error.contains("NoApplicationProtocol"), "{error}");
        until("a task stayed", || executor.active() == 0).await;
    });
}

/// Bodies beyond the first flow control window of 64 KiB in both directions.
#[test]
fn streams_share_one_connection() {
    const STREAMS: usize = 50;
    let runtime = Runtime::new(2, 256).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    within(async {
        let (client, server) = secure().await;
        let connection = builder(&executor).serve_connection(Compat::new(server), service_fn(echo));
        executor.execute(async move { connection.await.unwrap() });
        let sender = open(client, &executor).await;
        let requests: Vec<_> = (0..STREAMS)
            .map(|id| {
                let mut sender = sender.clone();
                let work = async move {
                    let body = Bytes::from(vec![id as u8; 80_000 + id * 7_919]);
                    sender.ready().await.unwrap();
                    let response = sender.send_request(post(body.clone())).await.unwrap();
                    assert_eq!(response.version(), Version::HTTP_2);
                    let received = response.into_body().collect().await.unwrap();
                    assert!(received.to_bytes() == body);
                };
                runtime.spawner().spawn(work).ok().unwrap()
            })
            .collect();
        for request in requests {
            request.await.unwrap();
        }
        drop(sender);
        until("a task stayed", || executor.active() == 0).await;
        assert_eq!(executor.rejected(), 0);
    });
}

#[test]
fn a_dropped_request_cancels_its_handler() {
    struct Running(Arc<AtomicUsize>);
    impl Drop for Running {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let running = Arc::new(AtomicUsize::new(0));
    within(async {
        let (client, server) = secure().await;
        let count = running.clone();
        let service = service_fn(move |request: Request<Incoming>| {
            let count = count.clone();
            async move {
                if request.method() == hyper::Method::GET {
                    count.fetch_add(1, SeqCst);
                    let _running = Running(count);
                    pending::<()>().await;
                }
                echo(request).await
            }
        });
        let connection = builder(&executor).serve_connection(Compat::new(server), service);
        executor.execute(async move { connection.await.unwrap() });
        let mut sender = open(client, &executor).await;
        let hang = Request::get("https://localhost/").body(Full::default());
        let request = sender.send_request(hang.unwrap());
        let started = until("the handler did not start", || running.load(SeqCst) == 1);
        // This drops the request.
        assert!(matches!(either(request, started).await, Either::Right(())));
        until("the handler stayed", || running.load(SeqCst) == 0).await;
        let response = sender.send_request(post("next".into())).await.unwrap();
        let received = response.into_body().collect().await.unwrap();
        assert_eq!(received.to_bytes(), "next");
    });
}

/// The open stream is answered, then the connection ends with close_notify.
#[test]
fn graceful_shutdown_ends_tls_cleanly() {
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let started = Arc::new(AtomicUsize::new(0));
    within(async {
        let (client, server) = secure().await;
        let rest = client.rest();
        let seen = started.clone();
        let service = service_fn(move |request| {
            seen.fetch_add(1, SeqCst);
            async move {
                sleep(Duration::from_millis(50)).await;
                echo(request).await
            }
        });
        let connection = builder(&executor).serve_connection(Compat::new(server), service);
        let serve = async {
            let mut connection = std::pin::pin!(connection);
            let begun = until("no request", || started.load(SeqCst) == 1);
            let early = either(connection.as_mut(), begun).await;
            assert!(matches!(early, Either::Right(())));
            connection.as_mut().graceful_shutdown();
            connection.await.unwrap();
        };
        let request = async {
            let mut sender = open(client, &executor).await;
            let response = sender.send_request(post("last".into())).await.unwrap();
            let received = response.into_body().collect().await.unwrap();
            assert_eq!(received.to_bytes(), "last");
            until("the connection stayed", || executor.active() == 0).await;
        };
        join(serve, request).await;
        assert_eq!(rest.end().await, End::Clean);
    });
}

/// One frame, then silence.
struct Unfinished(bool);
impl Body for Unfinished {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        if std::mem::replace(&mut self.0, true) {
            return Poll::Pending;
        }
        Poll::Ready(Some(Ok(Frame::data("half".into()))))
    }
}

/// Neither a body nor a connection may look complete.
#[test]
fn a_connection_cut_without_close_notify_fails_its_streams() {
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    within(async {
        let (client, server) = secure().await;
        let rest = client.rest();
        let service = service_fn(async |_| Ok::<_, Infallible>(Response::new(Unfinished(false))));
        let connection = builder(&executor).serve_connection(Compat::new(server), service);
        let server = runtime.spawner().spawn(connection).ok().unwrap();
        let mut sender = open(client, &executor).await;
        let response = sender.send_request(post("".into())).await.unwrap();
        let mut body = response.into_body();
        let first = body.frame().await.unwrap().unwrap();
        assert_eq!(first.into_data().unwrap(), "half");
        // This drops the connection and closes its socket.
        drop(server);
        let next = body.frame().await;
        assert!(matches!(next, Some(Err(_))), "{next:?}");
        assert!(sender.send_request(post("".into())).await.is_err());
        until("the connection stayed", || executor.active() == 0).await;
        // The socket of the server had unread input or not.
        let end = rest.end().await;
        let kinds = [io::ErrorKind::UnexpectedEof, io::ErrorKind::ConnectionReset];
        assert!(kinds.map(End::Failed).contains(&end), "{end:?}");
    });
}

/// The echo sends while it receives, and a download runs beside it. If a full
/// direction blocked the other one, both would stall.
#[test]
fn a_large_upload_and_downloads_share_the_connection() {
    const LENGTH: usize = 8 << 20;
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    within(async {
        let (client, server) = secure().await;
        let service = service_fn(async |request: Request<Incoming>| {
            Ok::<_, Infallible>(Response::new(if request.method() == hyper::Method::POST {
                request.into_body().boxed()
            } else {
                let body = Full::new(Bytes::from(vec![7; LENGTH]));
                body.map_err(|never| match never {}).boxed()
            }))
        });
        let connection = builder(&executor).serve_connection(Compat::new(server), service);
        executor.execute(async move { connection.await.unwrap() });
        let mut sender = open(client, &executor).await;
        let mut other = sender.clone();
        let upload = async {
            let body: Bytes = (0..LENGTH).map(|n| (n / 251) as u8).collect();
            let response = sender.send_request(post(body.clone())).await.unwrap();
            let echoed = response.into_body().collect().await.unwrap().to_bytes();
            assert!(echoed == body);
        };
        let download = async {
            let request = Request::get("https://localhost/").body(Full::default());
            let response = other.send_request(request.unwrap()).await.unwrap();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert!(body.len() == LENGTH && body.iter().all(|byte| *byte == 7));
        };
        join(upload, download).await;
    });
}
