//! HTTP over TLS with both directions full at once, on the multi-worker
//! runtime. Neither side of either protocol splits its stream.
mod common;
use common::*;
use ritsu::{
    io::{TcpListener, TcpStream},
    stream,
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    serve_with, Body, ClientConnection, ConnectionConfig, Error, Exchange, Response, ServeConfig,
};
use ritsu_tls::{Acceptor, Connector, TlsStream};
use std::{sync::Arc, time::Duration};

/// Far more than TLS and both sockets can buffer.
const SIZE: usize = 8 << 20;
const PIECE: usize = 50_000;

/// Refuse at once, or return each piece before reading the next one.
async fn answer(mut exchange: Exchange<TlsStream<TcpStream>>) -> Result<(), Error> {
    if exchange.request().path() == "/refuse" {
        let refusal = Response::new(Status::CONTENT_TOO_LARGE).body("too large");
        return exchange.respond(refusal).await;
    }
    exchange.start(Status::OK, Headers::new(), None).await?;
    let mut piece = vec![0; 30_000];
    loop {
        match exchange.read(&mut piece).await? {
            0 => return Ok(()),
            n => exchange.write(&piece[..n]).await?,
        }
    }
}

fn byte(client: usize, position: usize) -> u8 {
    (position % 251) as u8 ^ client as u8
}

fn upload(client: usize) -> Body {
    let pieces = (0..SIZE).step_by(PIECE).map(move |start| {
        let end = SIZE.min(start + PIECE);
        Ok((start..end).map(|n| byte(client, n)).collect())
    });
    Body::stream(None, stream::iter(pieces))
}

async fn exchange(connector: Connector, port: u16, client: usize) {
    let stream = TcpStream::connect(([127, 0, 0, 1], port).into())
        .await
        .unwrap();
    let stream = connector.connect(name("localhost"), stream).await.unwrap();
    // Only a hang can exceed these.
    let long = Duration::from_secs(100);
    let config = ConnectionConfig {
        response_timeout: long,
        body_timeout: long,
        write_timeout: long,
        ..ConnectionConfig::default()
    };
    let mut c = ClientConnection::new(stream, config);
    let headers = Headers::from_pairs([("Host", "localhost")]).unwrap();
    for _ in 0..2 {
        let sending = c.send(&Method::Post, "/echo", &headers, upload(client));
        assert_eq!(sending.await.unwrap().status, Status::OK);
        let mut piece = vec![0; 10_000];
        let mut position = 0;
        loop {
            let count = c.read(&mut piece).await.unwrap();
            if count == 0 {
                break;
            }
            for (offset, &got) in piece[..count].iter().enumerate() {
                assert_eq!(got, byte(client, position + offset));
            }
            position += count;
        }
        assert_eq!(position, SIZE);
        assert!(c.is_reusable());
    }
    // This request never ends, so only an early response can finish it.
    let endless = Body::stream(
        None,
        stream::unfold((), |()| async { Some((Ok(vec![0; PIECE]), ())) }),
    );
    let sending = c.send(&Method::Post, "/refuse", &headers, endless);
    assert_eq!(sending.await.unwrap().status, Status::CONTENT_TOO_LARGE);
    assert_eq!(c.read_to_end(99).await.unwrap(), b"too large");
    assert!(!c.is_reusable());
}

#[test]
fn large_uploads_echoes_and_early_refusals_do_not_stall() {
    let runtime = Runtime::new(4, 64).unwrap();
    let ca = Authority::new();
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    let connector = Connector::new(Arc::new(ca.client()));
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = CancellationToken::new();
    let setup = move |stream| {
        let acceptor = acceptor.clone();
        async move { acceptor.accept(stream).await }
    };
    let mut config = ServeConfig {
        setup_timeout: Duration::from_secs(100),
        ..ServeConfig::default()
    };
    config.connection.max_body_bytes = Some(SIZE as u64);
    // Closing early would reset the stream under a client that is still
    // reading the refusal. The client ends this wait by closing.
    config.connection.drain_timeout = Duration::from_secs(100);
    config.connection.body_timeout = Duration::from_secs(100);
    config.connection.write_timeout = Duration::from_secs(100);
    let spawner = runtime.spawner();
    let serving = serve_with(listener, spawner, config, stop.clone(), setup, answer);
    let server = runtime.spawn(serving).ok().unwrap();
    let clients: Vec<_> = (0..4)
        .map(|n| {
            runtime
                .spawn(exchange(connector.clone(), port, n))
                .ok()
                .unwrap()
        })
        .collect();
    run(async {
        for client in clients {
            client.await.expect("a client failed");
        }
        stop.cancel();
        let report = server.await.unwrap().unwrap();
        assert_eq!((report.accepted, report.failed, report.aborted), (4, 0, 0));
    });
}
