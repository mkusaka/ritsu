//! The accept loop over real sockets.
mod common;
use common::within;
use ritsu::{
    io::{Listener, Stream},
    sync::{CancellationToken, Notify},
    Runtime,
};
use ritsu_http::{proto::Status, serve, serve_with, Error, Exchange, Response, ServeConfig};
use std::{io, net::SocketAddr, time::Duration};

fn listen() -> (Listener, SocketAddr) {
    let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

async fn path(mut exchange: Exchange<Stream>) -> Result<(), Error> {
    assert!(exchange.peer().is_some());
    if exchange.request().path() == "/panic" {
        panic!("requested");
    }
    let text = exchange.request().path().to_owned();
    exchange.respond(Response::new(Status::OK).body(text)).await
}

/// Send one request that closes the connection and return the response.
async fn fetch(address: SocketAddr, path: &str) -> io::Result<String> {
    let mut stream = Stream::connect(address).await?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut text = Vec::new();
    let mut piece = [0; 512];
    loop {
        match stream.read(&mut piece).await? {
            0 => return Ok(String::from_utf8(text).unwrap()),
            n => text.extend_from_slice(&piece[..n]),
        }
    }
}

#[test]
fn many_connections_survive_panics_and_shut_down() {
    let runtime = Runtime::new(2, 64).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let config = ServeConfig {
        max_connections: 4,
        ..ServeConfig::default()
    };
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), path);
    server.spawn(serving).ok().unwrap();
    let mut clients = runtime.group();
    for n in 0..24 {
        let client = async move {
            let path = if n % 8 == 0 {
                "/panic".into()
            } else {
                format!("/{n}")
            };
            let text = fetch(address, &path).await.unwrap();
            match n % 8 {
                0 => text.starts_with("HTTP/1.1 500 "),
                _ => text.starts_with("HTTP/1.1 200 ") && text.ends_with(&path),
            }
        };
        clients.spawn(client).ok().unwrap();
    }
    within(async {
        for result in clients.join_all().await {
            assert!(result.unwrap());
        }
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        let report = report.unwrap().unwrap();
        assert_eq!((report.accepted, report.failed, report.aborted), (24, 3, 0));
        assert!(fetch(address, "/").await.is_err());
    });
}

#[test]
fn shutdown_waits_for_a_running_handler_and_closes_idle_peers() {
    let runtime = Runtime::new(2, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let (entered, release) = (Notify::new(), Notify::new());
    let (signal, gate) = (entered.clone(), release.clone());
    let handler = move |mut exchange: Exchange<Stream>| {
        let (signal, gate) = (signal.clone(), gate.clone());
        async move {
            signal.notify_one();
            gate.notified().await;
            exchange
                .respond(Response::new(Status::OK).body("late"))
                .await
        }
    };
    let mut server = runtime.join_set();
    let config = ServeConfig::default();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
    server.spawn(serving).ok().unwrap();
    let mut clients = runtime.join_set();
    clients.spawn(fetch(address, "/")).ok().unwrap();
    within(async {
        entered.notified().await;
        let mut idle = Stream::connect(address).await.unwrap();
        stop.cancel();
        // Closed by the server, or refused with the listener.
        assert!(matches!(idle.read(&mut [0]).await, Ok(0) | Err(_)));
        release.notify_one();
        let (_, text) = clients.join_next().await.unwrap();
        let text = text.unwrap().unwrap();
        assert!(text.ends_with("late") && text.contains("Connection: close"));
        let (_, report) = server.join_next().await.unwrap();
        assert_eq!(report.unwrap().unwrap().aborted, 0);
    });
}

#[test]
fn setup_failure_or_delay_affects_one_connection() {
    let runtime = Runtime::new(2, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    // Stands in for a handshake that needs one byte from the client.
    let setup = |mut stream: Stream| async move {
        let mut byte = [0];
        stream.read_exact(&mut byte).await?;
        match &byte {
            b"+" => Ok(stream),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    };
    let config = ServeConfig {
        setup_timeout: Duration::from_secs(20),
        ..ServeConfig::default()
    };
    let mut server = runtime.join_set();
    let serving = serve_with(
        listener,
        runtime.spawner(),
        config,
        stop.clone(),
        setup,
        path,
    );
    server.spawn(serving).ok().unwrap();
    within(async {
        let _silent = Stream::connect(address).await.unwrap();
        let refused = fetch(address, "/").await;
        assert!(refused.map_or(true, |text| text.is_empty()));
        let mut stream = Stream::connect(address).await.unwrap();
        stream
            .write_all(b"+GET /x HTTP/1.1\r\nHost: a\r\n\r\n")
            .await
            .unwrap();
        let mut start = [0; 12];
        stream.read_exact(&mut start).await.unwrap();
        assert_eq!(&start, b"HTTP/1.1 200");
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        assert_eq!(report.unwrap().unwrap().accepted, 3);
    });
}

#[test]
fn dropping_the_server_cancels_its_connections() {
    let runtime = Runtime::new(1, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let serving = serve(
        listener,
        runtime.spawner(),
        ServeConfig::default(),
        stop,
        path,
    );
    within(async {
        let mut serving = Box::pin(serving);
        let mut stream = Stream::connect(address).await.unwrap();
        let mut start = [0; 12];
        let exchange = async {
            stream
                .write_all(b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n")
                .await?;
            stream.read_exact(&mut start).await
        };
        let mut exchange = Box::pin(exchange);
        std::future::poll_fn(|cx| {
            use std::future::Future;
            assert!(serving.as_mut().poll(cx).is_pending());
            exchange.as_mut().poll(cx)
        })
        .await
        .unwrap();
        drop((serving, exchange));
        // Read the rest of the response, then the end of the stream.
        let mut rest = [0; 256];
        while matches!(stream.read(&mut rest).await, Ok(1..)) {}
    });
}
