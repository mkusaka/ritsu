//! HTTP/2 of hyper on Ritsu's sockets, timers and tasks, without TLS.
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{
    body::Incoming, client::conn::http2 as client, rt::Executor, server::conn::http2 as server,
    service::service_fn, Request, Response, Version,
};
use ritsu::{
    io::{sleep, timeout, Listener, Stream},
    LocalExecutor, Runtime,
};
use ritsu_compat::{Compat, HyperExecutor, HyperTimer};
use std::{
    convert::Infallible,
    future::{pending, Future},
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(20);
type Sender = client::SendRequest<Full<Bytes>>;

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("test timed out")
}
fn bind() -> (Listener, SocketAddr) {
    let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr)
}
async fn echo(request: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    assert_eq!(request.version(), Version::HTTP_2);
    let body = request.into_body().collect().await.unwrap().to_bytes();
    Ok(Response::new(Full::new(body)))
}
fn builder(executor: &HyperExecutor) -> server::Builder<HyperExecutor> {
    let mut builder = server::Builder::new(executor.clone());
    builder.timer(HyperTimer);
    builder
}
/// Connect and drive the connection as a task of the executor.
async fn connect(addr: SocketAddr, executor: &HyperExecutor) -> Sender {
    let stream = Compat::new(Stream::connect(addr).await.unwrap());
    let (sender, connection) = client::Builder::new(executor.clone())
        .timer(HyperTimer)
        .handshake(stream)
        .await
        .unwrap();
    executor.execute(async move {
        let _ = connection.await;
    });
    sender
}
fn post(body: Bytes) -> Request<Full<Bytes>> {
    Request::post("http://localhost/")
        .body(Full::new(body))
        .unwrap()
}
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let wait = async {
        while !done() {
            sleep(Duration::from_millis(1)).await;
        }
    };
    timeout(LIMIT, wait)
        .await
        .unwrap_or_else(|_| panic!("{what}"));
}

/// Many requests at once on one connection, with bodies beyond the first flow
/// control window of 64 KiB in both directions.
#[test]
fn streams_share_one_connection() {
    const STREAMS: usize = 50;
    let runtime = Runtime::new(2, 256).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    within(async {
        let (listener, addr) = bind();
        let accept = async {
            let (stream, _) = listener.accept().await.unwrap();
            let connection =
                builder(&executor).serve_connection(Compat::new(stream), service_fn(echo));
            executor.execute(async move { connection.await.unwrap() });
        };
        let (sender, ()) = ritsu::future::join(connect(addr, &executor), accept).await;
        let requests: Vec<_> = (0..STREAMS)
            .map(|id| {
                let mut sender = sender.clone();
                let work = async move {
                    let body = Bytes::from(vec![id as u8; id * 7_919]);
                    sender.ready().await.unwrap();
                    let response = sender.send_request(post(body.clone())).await.unwrap();
                    assert_eq!(response.version(), Version::HTTP_2);
                    let received = response.into_body().collect().await.unwrap();
                    assert_eq!(received.to_bytes(), body);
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

/// A client that gives up a request resets the stream, and the server drops the
/// handler while the connection goes on.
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
        let (listener, addr) = bind();
        let count = running.clone();
        let accept = async {
            let (stream, _) = listener.accept().await.unwrap();
            let service = service_fn(move |request: Request<Incoming>| {
                let count = count.clone();
                async move {
                    if request.uri().path() == "/hang" {
                        count.fetch_add(1, SeqCst);
                        let _running = Running(count);
                        pending::<()>().await;
                    }
                    echo(request).await
                }
            });
            let connection = builder(&executor).serve_connection(Compat::new(stream), service);
            executor.execute(async move { connection.await.unwrap() });
        };
        let (mut sender, ()) = ritsu::future::join(connect(addr, &executor), accept).await;
        let hang = Request::get("http://localhost/hang")
            .body(Full::default())
            .unwrap();
        let request = sender.send_request(hang);
        let waiting = timeout(LIMIT, async {
            let started = until("the handler did not start", || running.load(SeqCst) == 1);
            matches!(
                ritsu::future::either(request, started).await,
                ritsu::future::Either::Right(())
            )
        });
        assert!(waiting.await.unwrap(), "the hanging request was answered");
        until("the handler stayed", || running.load(SeqCst) == 0).await;
        let response = sender.send_request(post("next".into())).await.unwrap();
        let received = response.into_body().collect().await.unwrap();
        assert_eq!(received.to_bytes(), "next");
    });
}

/// Pings need the timer. A peer that never answers them loses its connection.
#[test]
fn a_silent_peer_is_disconnected_by_pings() {
    let runtime = Runtime::new(1, 16).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    within(async {
        let (listener, addr) = bind();
        let mut peer = Stream::connect(addr).await.unwrap();
        // The connection preface and an empty SETTINGS frame, then silence.
        peer.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut builder = builder(&executor);
        builder
            .keep_alive_interval(Duration::from_millis(20))
            .keep_alive_timeout(Duration::from_millis(20));
        let error = builder
            .serve_connection(Compat::new(stream), service_fn(echo))
            .await
            .unwrap_err();
        assert!(error.is_timeout(), "{error:?}");
    });
}

/// A graceful shutdown answers the request that has started.
#[test]
fn graceful_shutdown_finishes_open_streams() {
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let started = Arc::new(AtomicUsize::new(0));
    within(async {
        let (listener, addr) = bind();
        let seen = started.clone();
        let serve = async {
            let (stream, _) = listener.accept().await.unwrap();
            let service = service_fn(move |request| {
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, SeqCst);
                    sleep(Duration::from_millis(50)).await;
                    echo(request).await
                }
            });
            let connection = builder(&executor).serve_connection(Compat::new(stream), service);
            let mut connection = std::pin::pin!(connection);
            let begun = until("no request", || started.load(SeqCst) == 1);
            let early = ritsu::future::either(connection.as_mut(), begun).await;
            assert!(matches!(early, ritsu::future::Either::Right(())));
            connection.as_mut().graceful_shutdown();
            connection.await.unwrap();
        };
        let request = async {
            let mut sender = connect(addr, &executor).await;
            let response = sender.send_request(post("last".into())).await.unwrap();
            let received = response.into_body().collect().await.unwrap();
            assert_eq!(received.to_bytes(), "last");
        };
        ritsu::future::join(serve, request).await;
    });
}

/// hyper spawns each stream. In a full runtime a stream is refused, and its
/// client gets an error instead of waiting forever.
#[test]
fn a_full_runtime_fails_streams_without_a_hang() {
    let serving = Runtime::new(1, 2).unwrap();
    let requesting = Runtime::new(1, 64).unwrap();
    let (server, client) = (
        HyperExecutor::new(serving.spawner()),
        HyperExecutor::new(requesting.spawner()),
    );
    within(async {
        let (listener, addr) = bind();
        let accept = async {
            let (stream, _) = listener.accept().await.unwrap();
            let slow = service_fn(|request| async {
                sleep(Duration::from_millis(100)).await;
                echo(request).await
            });
            let connection = builder(&server).serve_connection(Compat::new(stream), slow);
            server.execute(async move {
                let _ = connection.await;
            });
        };
        let (sender, ()) = ritsu::future::join(connect(addr, &client), accept).await;
        // One place is left beside the connection.
        let requests: Vec<_> = (0..8)
            .map(|_| {
                let mut sender = sender.clone();
                let work = async move { sender.send_request(post("x".into())).await.is_ok() };
                requesting.spawner().spawn(work).ok().unwrap()
            })
            .collect();
        let mut answered = 0;
        for request in requests {
            answered += usize::from(request.await.unwrap());
        }
        assert_eq!((answered, server.rejected()), (1, 7));
    });
}
