//! HTTP/2 clients and servers with bounded runs.
#![allow(dead_code)]
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{
    body::Incoming, client::conn::http2 as client, rt::Executor, server::conn::http2 as server,
    Request, Response, Version,
};
use ritsu::{
    io::{PollRead, PollWrite, TcpListener, TcpStream},
    time::{sleep, timeout},
    LocalExecutor,
};
use ritsu_compat::{Compat, HyperExecutor, HyperTimer};
use std::{convert::Infallible, future::Future, net::SocketAddr, time::Duration};

pub const LIMIT: Duration = Duration::from_secs(20);
pub type Sender = client::SendRequest<Full<Bytes>>;

pub fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("test timed out")
}
pub fn bind() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr)
}
pub async fn echo(request: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    assert_eq!(request.version(), Version::HTTP_2);
    let body = request.into_body().collect().await.unwrap().to_bytes();
    Ok(Response::new(Full::new(body)))
}
pub fn builder(executor: &HyperExecutor) -> server::Builder<HyperExecutor> {
    let mut builder = server::Builder::new(executor.clone());
    builder.timer(HyperTimer);
    builder
}
pub async fn connect(addr: SocketAddr, executor: &HyperExecutor) -> Sender {
    open(TcpStream::connect(addr).await.unwrap(), executor).await
}
/// Speak HTTP/2 on the stream and drive it as a task of the executor.
pub async fn open<T>(stream: T, executor: &HyperExecutor) -> Sender
where
    T: PollRead + PollWrite + Unpin + 'static,
{
    let (sender, connection) = client::Builder::new(executor.clone())
        .timer(HyperTimer)
        .handshake(Compat::new(stream))
        .await
        .unwrap();
    executor.execute(async move {
        let _ = connection.await;
    });
    sender
}
pub fn post(body: Bytes) -> Request<Full<Bytes>> {
    Request::post("http://localhost/")
        .body(Full::new(body))
        .unwrap()
}
pub async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let wait = async {
        while !done() {
            sleep(Duration::from_millis(1)).await;
        }
    };
    timeout(LIMIT, wait)
        .await
        .unwrap_or_else(|_| panic!("{what}"));
}
