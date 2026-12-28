//! The pooling client of hyper-util with Ritsu's sockets, TLS, timers and
//! tasks, and a check that no Tokio runtime exists.
mod common;
#[path = "common/tls.rs"]
mod tls;
use bytes::Bytes;
use common::*;
use http_body_util::{BodyExt, Full};
use hyper::{
    body::Incoming,
    rt::{Executor, Read, ReadBufCursor, Write},
    server,
    service::service_fn,
    Request, Response, Uri,
};
use hyper_util::client::legacy::{
    connect::{Connected, Connection},
    Client,
};
use ritsu::{io::TcpStream, Runtime};
use ritsu_compat::{Compat, HyperExecutor, HyperTimer};
use ritsu_tls::Connector;
use std::{
    convert::Infallible,
    future::Future,
    io::{self, IoSlice},
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};
use tls::{acceptor, connector, name, Authority, Secure};

/// Connects to one address. A real client resolves the host of the URI.
#[derive(Clone)]
struct Connect {
    addr: SocketAddr,
    tls: Connector,
}
impl tower_service::Service<Uri> for Connect {
    type Response = Pooled;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Pooled>> + Send>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, uri: Uri) -> Self::Future {
        let Self { addr, tls } = self.clone();
        Box::pin(async move {
            let host = name(uri.host().expect("an absolute URI"));
            let stream = tls.connect(host, TcpStream::connect(addr).await?).await?;
            Ok(Pooled(Compat::new(stream)))
        })
    }
}

/// Tells the pool which protocol the connection speaks.
struct Pooled(Compat<Secure>);
impl Connection for Pooled {
    fn connected(&self) -> Connected {
        match self.0.get_ref().alpn_protocol() {
            Some(b"h2") => Connected::new().negotiated_h2(),
            _ => Connected::new(),
        }
    }
}
impl Read for Pooled {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, dst)
    }
}
impl Write for Pooled {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, src)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write_vectored(cx, src)
    }
    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// A task in Tokio's context would find its runtime here.
fn assert_no_tokio() {
    assert!(tokio::runtime::Handle::try_current().is_err());
    #[cfg(target_os = "linux")]
    for thread in std::fs::read_dir("/proc/self/task").unwrap() {
        // A thread may have ended since.
        let name = std::fs::read_to_string(thread.unwrap().path().join("comm"));
        assert!(!name.unwrap_or_default().contains("tokio"));
    }
}

/// Returns the number of connections that the server saw.
fn fetch(protocol: &str, together: usize) -> usize {
    let runtime = Runtime::new(2, 256).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    // Only the tasks of the client, so that the test can wait for them.
    let own = HyperExecutor::new(runtime.spawner());
    let http2 = protocol == "h2";
    // The pool keeps a task to close idle connections, unless they never expire.
    let idle = http2.then_some(Duration::from_secs(60));
    let ca = Authority::new();
    let accepted = Arc::new(AtomicUsize::new(0));
    within(async {
        let (listener, addr) = bind();
        let (acceptor, count) = (acceptor(&ca, &[protocol]), accepted.clone());
        let connections = executor.clone();
        let server = runtime.spawner().spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                count.fetch_add(1, SeqCst);
                let (acceptor, executor) = (acceptor.clone(), connections.clone());
                connections.execute(async move {
                    let stream = acceptor.accept(stream).await.unwrap();
                    let answer = service_fn(async |request: Request<Incoming>| {
                        assert_no_tokio();
                        let body = request.into_body().collect().await.unwrap();
                        Ok::<_, Infallible>(Response::new(Full::new(body.to_bytes())))
                    });
                    // The client may drop an idle connection at any time.
                    let _ = if stream.alpn_protocol() == Some(b"h2") {
                        let stream = Compat::new(stream);
                        builder(&executor).serve_connection(stream, answer).await
                    } else {
                        server::conn::http1::Builder::new()
                            .timer(HyperTimer)
                            .serve_connection(Compat::new(stream), answer)
                            .await
                    };
                });
            }
        });
        let server = server.ok().unwrap();
        let tls = connector(&ca, &["h2", "http/1.1"]);
        let client: Client<_, Full<Bytes>> = Client::builder(own.clone())
            .timer(HyperTimer)
            .pool_timer(HyperTimer)
            .pool_idle_timeout(idle)
            .build(Connect { addr, tls });
        for _ in 0..3 {
            let requests = (0..together).map(|id| {
                let client = client.clone();
                let work = async move {
                    assert_no_tokio();
                    let body = Bytes::from(vec![id as u8; 100_000]);
                    let request = Request::post("https://localhost/").body(body.clone().into());
                    let response = client.request(request.unwrap()).await.unwrap();
                    let received = response.into_body().collect().await.unwrap();
                    assert!(received.to_bytes() == body);
                };
                runtime.spawner().spawn(work).ok().unwrap()
            });
            for request in requests.collect::<Vec<_>>() {
                request.await.unwrap();
            }
            if !http2 {
                // A task that was there before the response puts the connection
                // back. The end of the body does not wait for it. Afterwards
                // only open connections have a task.
                until("a connection did not return to the pool", || {
                    own.active() <= accepted.load(SeqCst)
                })
                .await;
            }
        }
        drop(server);
    });
    accepted.load(SeqCst)
}

#[test]
fn the_pool_reuses_connections_without_a_tokio_runtime() {
    // Requests may race to open the first connection. Later rounds reuse one.
    assert!(fetch("h2", 1) == 1);
    let shared = fetch("h2", 10);
    assert!((1..=10).contains(&shared), "{shared} connections");
    assert_eq!(fetch("http/1.1", 1), 1);
}
