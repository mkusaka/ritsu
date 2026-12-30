//! Usage: http_load [requests] [concurrency] [address]
//!
//! Sends a fixed number of requests and checks each status and body. Without
//! an address it starts its own server. Otherwise the address must belong to
//! the hello_server example. Exits with an error on any mismatch. The rate is
//! an observation of this machine, not a benchmark.
use ritsu::{
    io::{TcpListener, TcpStream},
    sync::CancellationToken,
    time::timeout,
    LocalExecutor, Runtime,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    serve, Client, ClientConfig, Error, Exchange, Response, ServeConfig, TcpConnector,
};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(300);

async fn handle(mut exchange: Exchange<TcpStream>) -> Result<(), Error> {
    let response = match exchange.request().path() {
        "/echo" => Response::new(Status::OK).body(exchange.read_to_end(1 << 20).await?),
        _ => Response::text(Status::OK, "Hello from Ritsu\n"),
    };
    exchange.respond(response).await
}

/// Every third request is a GET. The others echo a body unique to them.
async fn check(client: &Client<TcpConnector>, address: SocketAddr, n: u64) -> Result<(), Error> {
    let (method, path, body) = if n.is_multiple_of(3) {
        (Method::Get, "/", Vec::new())
    } else {
        let size = (n * 7919 % 20_000) as usize;
        let body = n.to_le_bytes().into_iter().cycle().take(size).collect();
        (Method::Post, "/echo", body)
    };
    let expected = match method {
        Method::Get => b"Hello from Ritsu\n".to_vec(),
        _ => body.clone(),
    };
    let url = format!("http://{address}{path}");
    let mut response = client.request(method, &url, Headers::new(), body).await?;
    let status = response.head().status;
    let body = response.read_to_end(1 << 20).await?;
    if status != Status::OK || body != expected {
        return Err(Error::other(format!("wrong response to request {n}")));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let requests: u64 = args.next().as_deref().unwrap_or("10000").parse()?;
    let concurrency: u64 = args.next().as_deref().unwrap_or("16").parse()?;
    let external: Option<SocketAddr> = args.next().map(|text| text.parse()).transpose()?;
    if concurrency == 0 || concurrency > 512 {
        return Err("concurrency must be from 1 to 512".into());
    }

    let runtime = Runtime::new(4, 1024)?;
    let shutdown = CancellationToken::new();
    let mut server = runtime.join_set();
    let address = match external {
        Some(address) => address,
        None => {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into())?;
            let address = listener.local_addr()?;
            let config = ServeConfig::default();
            let serving = serve(
                listener,
                runtime.spawner(),
                config,
                shutdown.clone(),
                handle,
            );
            server.spawn(serving).map_err(|_| "runtime is full")?;
            address
        }
    };
    let client = Client::new(TcpConnector::new(), {
        let mut config = ClientConfig::default();
        config.max_connections_per_origin = concurrency as usize;
        config.max_connections = concurrency as usize;
        config.max_idle_per_origin = concurrency as usize;
        config.max_idle = concurrency as usize;
        config
    });
    let mut workers = runtime.group();
    let start = Instant::now();
    for worker in 0..concurrency {
        let client = client.clone();
        let work = async move {
            for n in (worker..requests).step_by(concurrency as usize) {
                check(&client, address, n).await?;
            }
            Ok::<_, Error>(())
        };
        workers.spawn(work).map_err(|_| "runtime is full")?;
    }
    let work = async {
        for result in workers.join_all().await {
            result.map_err(|_| "a worker stopped")??;
        }
        let elapsed = start.elapsed();
        client.close_idle();
        shutdown.cancel();
        if let Some((_, report)) = server.join_next().await {
            println!("{:?}", report.map_err(|_| "the server stopped")??);
        }
        Ok::<_, Box<dyn std::error::Error>>(elapsed)
    };
    let elapsed = LocalExecutor::new()
        .run_until(timeout(LIMIT, work))
        .map_err(|_| "timed out")??;
    let rate = requests as f64 / elapsed.as_secs_f64();
    println!("Verified {requests} responses in {elapsed:.2?}, {rate:.0} per second");
    Ok(())
}
