//! A bounded soak of the example service with misbehaving clients.
//!
//! Set RITSU_HTTP_SOAK_ROUNDS for a longer run. This is the only test in its
//! binary, because it counts the descriptors of the whole process.
#[path = "../examples/kv_server.rs"]
#[allow(dead_code)]
mod kv_server;
use kv_server::{config, handle, Store};
use ritsu::{
    io::{TcpListener, TcpStream},
    stream,
    sync::CancellationToken,
    time::timeout,
    LocalExecutor, Runtime,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    serve, Body, Client, ClientConfig, Error, ServeReport, TcpConnector,
};
use std::{
    future::Future,
    net::SocketAddr,
    sync::Arc,
    task::{Context, Waker},
    time::Duration,
};

const WORKERS: usize = 2;
const CAPACITY: usize = 64;
const CLIENTS: u64 = 12;

async fn call(
    client: &Client<TcpConnector>,
    method: Method,
    url: &str,
    body: impl Into<Body>,
) -> Result<(u16, Vec<u8>), Error> {
    let mut response = client.request(method, url, Headers::new(), body).await?;
    let body = response.read_to_end(1 << 20).await?;
    Ok((response.head().status.code(), body))
}

/// Create, read, replace and delete a key owned by this client.
async fn behave(client: &Client<TcpConnector>, base: &str, id: u64, step: u64) {
    let url = format!("{base}/kv/key-{id}");
    let size = (id * 7919 + step * 104_729) % 65_536;
    let value: Vec<u8> = (0..size).map(|n| (n % 251) as u8 ^ id as u8).collect();
    let put = call(client, Method::Put, &url, value.clone()).await;
    assert_eq!(put.unwrap().0, 201);
    assert!(call(client, Method::Get, &url, "").await.unwrap() == (200, value));
    let pieces = (0..3).map(|n| Ok(vec![n; 1000]));
    let pieces = Body::stream(None, stream::iter(pieces.collect::<Vec<_>>()));
    assert_eq!(
        call(client, Method::Put, &url, pieces).await.unwrap().0,
        204
    );
    assert_eq!(
        call(client, Method::Get, &url, "").await.unwrap().1.len(),
        3000
    );
    assert_eq!(call(client, Method::Delete, &url, "").await.unwrap().0, 204);
    assert_eq!(call(client, Method::Get, &url, "").await.unwrap().0, 404);
}

/// End a connection in some way that a server must survive.
async fn misbehave(client: &Client<TcpConnector>, address: SocketAddr, step: u64) {
    let raw = [
        // Closed inside a head, inside a body, and with unread input.
        "GET /kv HT",
        "PUT /kv/raw HTTP/1.1\r\nHost: a\r\nContent-Length: 50\r\n\r\nshort",
        "GET /kv HTTP/1.1\r\nHost: a\r\n\r\nGET /kv HTTP/1.1\r\nHost: a\r\n\r\n",
        "POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
        "",
    ];
    let mut stream = TcpStream::connect(address).await.unwrap();
    let text = raw[step as usize % raw.len()];
    stream.write_all(text.as_bytes()).await.unwrap();
    drop(stream);
    // A request abandoned at an arbitrary point.
    let url = format!("http://{address}/kv/abandoned");
    let request = call(client, Method::Put, &url, vec![1; 60_000]);
    let _ = timeout(Duration::from_micros(step * 37 % 2000), request).await;
    let large = call(client, Method::Put, &url, vec![1; 70_000]).await;
    assert_eq!(large.unwrap().0, Status::CONTENT_TOO_LARGE.code());
}

/// Serve many clients on this runtime and stop again.
async fn round(runtime: &Runtime, steps: u64) -> ServeReport {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("http://{address}");
    let stop = CancellationToken::new();
    let store = Arc::new(Store::default());
    let mut config = config();
    // Never let a busy machine cut off a client that is about to read.
    config.connection.drain_timeout = Duration::from_secs(60);
    config.grace = Duration::from_secs(60);
    let shared = store.clone();
    let handler = move |exchange| handle(shared.clone(), exchange);
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
    server.spawn(serving).ok().unwrap();

    let mut limits = ClientConfig::default();
    limits.max_connections_per_origin = 8;
    let client = Client::new(TcpConnector::new(), limits);
    let mut group = runtime.group();
    for id in 0..CLIENTS {
        let (client, base) = (client.clone(), base.clone());
        let work = async move {
            for step in 0..steps {
                behave(&client, &base, id, step).await;
                misbehave(&client, address, id + step).await;
            }
        };
        group.spawn(work).ok().unwrap();
    }
    for result in group.join_all().await {
        result.unwrap();
    }
    assert_eq!(
        call(&client, Method::Get, &format!("{base}/health"), "")
            .await
            .unwrap()
            .0,
        200
    );
    assert_eq!(client.open_connections(), client.idle_connections());
    client.close_idle();
    assert_eq!(client.open_connections(), 0);
    stop.cancel();
    let report = server.join_next().await.unwrap().1.unwrap().unwrap();
    // Every handler has been destroyed together with its connection.
    assert_eq!((report.aborted, Arc::strong_count(&store)), (0, 1));
    report
}

fn descriptors() -> usize {
    #[cfg(unix)]
    return std::fs::read_dir("/dev/fd").unwrap().count();
    #[cfg(not(unix))]
    return 0;
}

/// A leaked task would occupy a place, so exactly filling the runtime shows
/// that none is left.
fn assert_no_tasks(runtime: &Runtime) {
    let fill: Vec<_> = (0..WORKERS * CAPACITY)
        .map(|_| runtime.spawn(std::future::pending::<()>()))
        .collect();
    assert!(fill.iter().all(Result::is_ok), "a task is still running");
    assert!(runtime.spawn(async {}).is_err());
}

#[test]
fn descriptors_and_tasks_return_to_the_start() {
    let rounds = std::env::var("RITSU_HTTP_SOAK_ROUNDS");
    let rounds: u64 = rounds.map_or(3, |text| text.parse().unwrap());
    // Foreign waits can lazily open a process-wide queue even if the first
    // service round never needs to promote a private socket registration.
    {
        let mut timer = std::pin::pin!(ritsu::time::sleep(Duration::from_secs(60)));
        assert!(timer
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    let idle = descriptors();
    let runtime = Runtime::new(WORKERS, CAPACITY).unwrap();
    // An in-flight wake can briefly retain the executor's queue after a round.
    let executor = LocalExecutor::new();
    let within = |future| {
        executor
            .run_until(timeout(Duration::from_secs(120), future))
            .expect("the soak stalled")
    };
    within(round(&runtime, 1));
    let start = descriptors();
    for _ in 0..rounds {
        let report = within(round(&runtime, 8));
        assert!(report.accepted > CLIENTS * 8 && report.failed > 0);
        assert_eq!(descriptors(), start);
    }
    assert_no_tasks(&runtime);
    runtime.shutdown_timeout(Duration::from_secs(60)).unwrap();
    drop(executor);
    assert_eq!(descriptors(), idle, "descriptors retained after shutdown");
}
