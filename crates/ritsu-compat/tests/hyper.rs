use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{
    body::Incoming,
    client, header,
    rt::{Executor, Timer as _},
    server,
    service::service_fn,
    Request, Response,
};
use ritsu::{
    io::{TcpListener, TcpStream},
    time::timeout,
    LocalExecutor, Runtime,
};
use ritsu_compat::{Compat, HyperExecutor, HyperTimer};
use std::{
    convert::Infallible,
    future::pending,
    net::SocketAddr,
    time::{Duration, Instant},
};
const LIMIT: Duration = Duration::from_secs(20);

fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("test timed out")
}
fn bind() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr)
}
async fn echo(request: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let body = request.into_body().collect().await.unwrap().to_bytes();
    Ok(Response::new(Full::new(body)))
}
async fn settled(executor: &HyperExecutor) {
    timeout(LIMIT, async {
        while executor.active() > 0 {
            ritsu::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("a task stayed in the executor");
}

#[test]
fn http1_client_and_server_over_loopback() {
    const CLIENTS: usize = 4;
    let runtime = Runtime::new(2, 32).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    within(async {
        let (listener, addr) = bind();
        let connections = executor.clone();
        let server = async {
            for _ in 0..CLIENTS {
                let (stream, _) = listener.accept().await.unwrap();
                let connection = server::conn::http1::Builder::new()
                    .timer(HyperTimer)
                    .header_read_timeout(LIMIT)
                    .serve_connection(Compat::new(stream), service_fn(echo));
                connections.execute(async move { connection.await.unwrap() });
            }
        };
        let mut clients = Vec::new();
        for id in 0..CLIENTS {
            let executor = executor.clone();
            let client = async move {
                let stream = Compat::new(TcpStream::connect(addr).await.unwrap());
                let (mut sender, connection) =
                    client::conn::http1::handshake(stream).await.unwrap();
                executor.execute(async move { connection.await.unwrap() });
                // Reuse one connection, with bodies beyond the scratch buffer.
                for size in [0, 5, 300_000] {
                    let body = Bytes::from(vec![id as u8; size]);
                    let request = Request::post("/")
                        .header(header::HOST, "localhost")
                        .body(Full::new(body.clone()))
                        .unwrap();
                    // The driver may still be finishing the preceding response.
                    sender.ready().await.unwrap();
                    let response = sender.send_request(request).await.unwrap();
                    assert!(response.status().is_success());
                    let received = response.into_body().collect().await.unwrap().to_bytes();
                    assert_eq!(received, body);
                }
            };
            clients.push(runtime.spawner().spawn(client).ok().unwrap());
        }
        server.await;
        for client in clients {
            client.await.unwrap();
        }
        // Dropping the senders closed every connection.
        settled(&executor).await;
        assert_eq!(executor.rejected(), 0);
    });
}

#[test]
fn header_timeout_closes_an_idle_connection() {
    within(async {
        let (listener, addr) = bind();
        let mut client = TcpStream::connect(addr).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        client.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        let error = server::conn::http1::Builder::new()
            .timer(HyperTimer)
            .header_read_timeout(Duration::from_millis(20))
            .serve_connection(Compat::new(stream), service_fn(echo))
            .await
            .unwrap_err();
        assert!(error.is_timeout());
    });
}

#[test]
fn timer_resets_and_stays_finished() {
    within(async {
        let start = Instant::now();
        let mut sleep = HyperTimer.sleep(Duration::from_secs(3600));
        assert!(timeout(Duration::from_millis(1), sleep.as_mut())
            .await
            .is_err());
        let deadline = start + Duration::from_millis(5);
        HyperTimer.reset(&mut sleep, deadline);
        sleep.as_mut().await;
        assert!(Instant::now() >= deadline);
        sleep.as_mut().await;
        HyperTimer.reset(&mut sleep, Instant::now() + Duration::from_secs(3600));
        assert!(timeout(Duration::from_millis(1), sleep.as_mut())
            .await
            .is_err());
        HyperTimer.sleep_until(start).await;
    });
}

#[test]
fn executor_owns_and_rejects_tasks() {
    struct Signal(std::sync::mpsc::Sender<()>);
    impl Drop for Signal {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let runtime = Runtime::new(1, 4).unwrap();
    let spawner = runtime.spawner();
    let executor = HyperExecutor::new(spawner.clone());
    executor.execute(async { 7 });
    within(settled(&executor));
    let (sent, dropped) = std::sync::mpsc::channel();
    let signal = Signal(sent.clone());
    let clone = executor.clone();
    executor.execute(async move {
        let _signal = signal;
        pending::<()>().await;
    });
    drop(executor);
    assert_eq!(clone.active(), 1);
    assert!(dropped.try_recv().is_err());
    // The last clone cancels what is left.
    drop(clone);
    dropped.recv_timeout(LIMIT).unwrap();

    let executor = HyperExecutor::new(spawner);
    drop(runtime);
    let signal = Signal(sent);
    executor.execute(async move { drop(signal) });
    dropped.recv_timeout(LIMIT).unwrap();
    assert_eq!((executor.active(), executor.rejected()), (0, 1));
}
