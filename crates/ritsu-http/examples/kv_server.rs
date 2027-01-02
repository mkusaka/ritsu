//! A key-value store over HTTP. Usage: kv_server [address] [--h2-prior-knowledge]
//!
//! ```text
//! curl -X PUT --data-binary hello http://127.0.0.1:8080/kv/greeting
//! curl http://127.0.0.1:8080/kv/greeting
//! curl http://127.0.0.1:8080/kv
//! curl -X DELETE http://127.0.0.1:8080/kv/greeting
//! ```
//!
//! Values live in memory. Their size and number are bounded, slow clients are
//! disconnected, and Ctrl-C or SIGTERM lets active requests finish.
mod common;
pub use common::serve;
use common::Exchange;
use ritsu::{
    io::{TcpListener, TcpStream},
    sync::CancellationToken,
    LocalExecutor, Runtime,
};
use ritsu_http::{
    proto::{InvalidHeader, Method, Status},
    BodyRate, Error, Response, ServeConfig,
};
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

const MAX_KEY: usize = 128;
const MAX_VALUE: usize = 64 * 1024;
const MAX_ENTRIES: usize = 10_000;

/// Values are shared, so no lock is held while one is sent.
#[derive(Default)]
pub struct Store(Mutex<BTreeMap<String, Arc<Vec<u8>>>>);

enum Route<'a> {
    Health,
    List,
    Entry(&'a str),
    BadKey,
    Unknown,
}

fn route(path: &str) -> Route<'_> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._".contains(&b);
    match path.strip_prefix("/kv/") {
        Some(key) if (1..=MAX_KEY).contains(&key.len()) && key.bytes().all(plain) => {
            Route::Entry(key)
        }
        Some(_) => Route::BadKey,
        None if path == "/kv" => Route::List,
        None if path == "/health" => Route::Health,
        None => Route::Unknown,
    }
}

fn not_allowed(allow: &str) -> Result<Response, InvalidHeader> {
    Response::text(Status::METHOD_NOT_ALLOWED, "Method not allowed\n").header("Allow", allow)
}

/// Answer one request.
pub async fn handle(store: Arc<Store>, mut exchange: Exchange<TcpStream>) -> Result<(), Error> {
    let request = exchange.request();
    let method = request.method.clone();
    let read = matches!(method, Method::Get | Method::Head);
    let response = match route(request.path()) {
        Route::Health if read => Response::text(Status::OK, "ok\n"),
        Route::List if read => {
            let keys = store.0.lock().unwrap();
            Response::text(
                Status::OK,
                keys.keys().map(|k| format!("{k}\n")).collect::<String>(),
            )
        }
        Route::Health | Route::List => not_allowed("GET, HEAD")?,
        Route::Entry(key) if read => {
            let value = store.0.lock().unwrap().get(key).cloned();
            match value {
                Some(value) => Response::new(Status::OK)
                    .header("Content-Type", "application/octet-stream")?
                    .body(value.to_vec()),
                None => Response::text(Status::NOT_FOUND, "No such key\n"),
            }
        }
        Route::Entry(key) if method == Method::Put => {
            let key = key.to_owned();
            // Oversized bodies fail here and are answered with 413.
            let value = Arc::new(exchange.read_to_end(MAX_VALUE).await?);
            put(&store, key, value)
        }
        Route::Entry(key) if method == Method::Delete => {
            match store.0.lock().unwrap().remove(key) {
                Some(_) => Response::new(Status::NO_CONTENT),
                None => Response::text(Status::NOT_FOUND, "No such key\n"),
            }
        }
        Route::Entry(_) => not_allowed("GET, HEAD, PUT, DELETE")?,
        Route::BadKey => Response::text(Status::BAD_REQUEST, "Invalid key\n"),
        Route::Unknown => Response::text(Status::NOT_FOUND, "Not found\n"),
    };
    exchange.respond(response).await
}

fn put(store: &Store, key: String, value: Arc<Vec<u8>>) -> Response {
    let mut entries = store.0.lock().unwrap();
    if entries.len() >= MAX_ENTRIES && !entries.contains_key(&key) {
        return Response::text(Status::SERVICE_UNAVAILABLE, "The store is full\n");
    }
    match entries.insert(key, value) {
        Some(_) => Response::new(Status::NO_CONTENT),
        None => Response::new(Status::CREATED),
    }
}

/// Limits suitable for untrusted clients.
pub fn config() -> ServeConfig {
    let mut config = ServeConfig::default();
    config.max_connections = 512;
    config.grace = Duration::from_secs(10);
    config.connection.body_total_timeout = Duration::from_secs(60);
    config.connection.min_body_rate = Some({
        let mut rate = BodyRate::default();
        rate.bytes_per_second = 1024;
        rate.grace = Duration::from_secs(5);
        rate
    });
    config
}

/// Cancel the token on the first signal. Elsewhere, run until killed.
async fn stop_on_signal(stop: CancellationToken) {
    #[cfg(unix)]
    match ritsu::signal::shutdown().await {
        Ok(_) => {
            println!("Shutting down");
            stop.cancel();
        }
        Err(error) => eprintln!("Cannot listen for signals: {error}"),
    }
    #[cfg(not(unix))]
    drop(stop);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::args().nth(1);
    let address: SocketAddr = address.as_deref().unwrap_or("127.0.0.1:8080").parse()?;
    let runtime = Runtime::new(4, 256)?;
    let listener = TcpListener::bind(address)?;
    println!("Listening on http://{}", listener.local_addr()?);

    let store = Arc::new(Store::default());
    let stop = CancellationToken::new();
    let executor = LocalExecutor::new();
    executor.spawn_local(stop_on_signal(stop.clone())).detach();
    let handler = move |exchange| handle(store.clone(), exchange);
    let serving = serve(
        listener,
        runtime.spawner(),
        config(),
        stop,
        handler,
        std::env::args().nth(2),
    );
    println!("{:?}", executor.run_until(serving)?);
    Ok(())
}
