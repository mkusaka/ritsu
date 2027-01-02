//! Usage: hello_server [address] [seconds] [--h2-prior-knowledge]
//!
//! Serves a greeting at / and returns request bodies at /echo. Runs until
//! killed, or shuts down gracefully after the given number of seconds.
mod common;
use common::{serve, Exchange};
use ritsu::{
    io::{TcpListener, TcpStream},
    sync::CancellationToken,
    time::sleep,
    LocalExecutor, Runtime,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    Error, Response, ServeConfig,
};
use std::{net::SocketAddr, time::Duration};

async fn handle(mut exchange: Exchange<TcpStream>) -> Result<(), Error> {
    let request = exchange.request();
    let response = match (&request.method, request.path()) {
        (Method::Get | Method::Head, "/") => Response::text(Status::OK, "Hello from Ritsu\n"),
        (Method::Post, "/echo") => return echo(exchange).await,
        (_, "/") => Response::new(Status::METHOD_NOT_ALLOWED).header("Allow", "GET, HEAD")?,
        (_, "/echo") => Response::new(Status::METHOD_NOT_ALLOWED).header("Allow", "POST")?,
        _ => Response::text(Status::NOT_FOUND, "Not found\n"),
    };
    exchange.respond(response).await
}

/// Return each piece as it arrives, in constant memory.
async fn echo(mut exchange: Exchange<TcpStream>) -> Result<(), Error> {
    let mut piece = [0; 4096];
    // Read before responding, which also permits a waiting client to send.
    let mut count = exchange.read(&mut piece).await?;
    exchange.start(Status::OK, Headers::new(), None).await?;
    while count > 0 {
        exchange.write(&piece[..count]).await?;
        count = exchange.read(&mut piece).await?;
    }
    exchange.finish().await
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let address: SocketAddr = args.next().as_deref().unwrap_or("127.0.0.1:8080").parse()?;
    let seconds: Option<u64> = args.next().map(|text| text.parse()).transpose()?;

    let runtime = Runtime::new(4, 1024)?;
    let listener = TcpListener::bind(address)?;
    println!("Listening on http://{}", listener.local_addr()?);
    let shutdown = CancellationToken::new();
    let executor = LocalExecutor::new();
    let _timer = seconds.map(|seconds| {
        let shutdown = shutdown.clone();
        executor.spawn_local(async move {
            sleep(Duration::from_secs(seconds)).await;
            shutdown.cancel();
        })
    });
    let config = ServeConfig::default();
    let report = executor.run_until(serve(
        listener,
        runtime.spawner(),
        config,
        shutdown,
        handle,
        args.next(),
    ))?;
    println!("{report:?}");
    Ok(())
}
