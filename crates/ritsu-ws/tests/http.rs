//! A WebSocket endpoint behind ritsu-http.
mod common;
use common::run;
use ritsu::{
    future::race,
    io::{Listener, Stream, Transfer},
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::{
    proto::{Headers, Status},
    serve, Error as HttpError, Exchange, Response, ServeConfig,
};
use ritsu_ws::{
    connect,
    frame::Role,
    handshake::{ClientRequest, HandshakeError, ServerOptions, UpgradeRequest},
    CloseCode, CloseFrame, Config, Error, Message, WebSocket,
};
use std::net::SocketAddr;

async fn handle(mut exchange: Exchange<Stream>) -> Result<(), HttpError> {
    if exchange.request().path() != "/echo" {
        return exchange.respond(Response::text(Status::OK, "page")).await;
    }
    let options = ServerOptions {
        protocols: vec!["echo".into()],
        ..Default::default()
    };
    let request = exchange.request();
    let answer = options.respond(&UpgradeRequest::new(
        request.method.as_str(),
        &request.target,
        request.headers.iter(),
    ));
    let upgrade = match answer {
        Ok(upgrade) => upgrade,
        Err(rejection) => {
            let mut response = Response::new(Status::new(rejection.status()).unwrap());
            for (name, value) in rejection.headers() {
                response = response.header(name, value)?;
            }
            return exchange.respond(response).await;
        }
    };
    let shutdown = exchange.shutdown_token();
    let headers = Headers::from_pairs(upgrade.headers())?;
    let (stream, early) = exchange.upgrade(headers).await?.into_parts();
    let socket = WebSocket::new(stream, Role::Server, Config::default(), early);
    echo(socket.unwrap(), shutdown)
        .await
        .map_err(HttpError::other)
}

async fn echo(mut socket: WebSocket<Stream>, shutdown: CancellationToken) -> Result<(), Error> {
    loop {
        let stop = async {
            shutdown.cancelled().await;
            Ok(None)
        };
        let Some(message) = race(socket.recv(), stop).await? else {
            break;
        };
        socket.send(&message).await?;
    }
    socket.close(CloseFrame::from(CloseCode::GOING_AWAY)).await
}

/// Run a client against the server, then shut it down. Returns the number of
/// failed connections.
fn with_server<F: std::future::Future<Output = ()>>(
    client: impl FnOnce(SocketAddr, CancellationToken) -> F,
) -> usize {
    let runtime = Runtime::new(2, 16).unwrap();
    let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let mut server = runtime.join_set();
    let config = ServeConfig::default();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), handle);
    assert!(server.spawn(serving).is_ok());
    let failed = run(async {
        client(address, stop.clone()).await;
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        report.unwrap().unwrap().failed as usize
    });
    runtime.shutdown();
    failed
}

async fn read_until(stream: &mut Stream, end: &str) -> String {
    let mut text = Vec::new();
    while !text.ends_with(end.as_bytes()) {
        let mut byte = [0];
        Transfer::new(&mut byte[..])
            .read_exact(stream)
            .await
            .unwrap();
        text.push(byte[0]);
    }
    String::from_utf8(text).unwrap()
}

#[test]
fn an_endpoint_echoes_and_says_goodbye_on_shutdown() {
    let failed = with_server(|address, stop| async move {
        let stream = Stream::connect(address).await.unwrap();
        let request = ClientRequest::new(address.to_string(), "/echo")
            .origin(format!("http://{address}"))
            .protocol("echo");
        let mut socket = connect(stream, &request, Config::default()).await.unwrap();
        assert_eq!(socket.protocol(), Some("echo"));
        for size in [0, 5, 100_000] {
            let message = Message::Text("x".repeat(size));
            socket.send(&message).await.unwrap();
            assert!(socket.recv().await.unwrap() == Some(message));
        }
        stop.cancel();
        assert_eq!(socket.recv().await.unwrap(), None);
        assert_eq!(socket.peer_close().unwrap().code(), CloseCode::GOING_AWAY);
    });
    assert_eq!(failed, 0);
}

#[test]
fn a_refusal_is_an_ordinary_response_and_frames_may_come_early() {
    let failed = with_server(|address, _| async move {
        let mut stream = Stream::connect(address).await.unwrap();
        let head = |version: &str| {
            format!(
                "GET /echo HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Version: {version}\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            )
        };
        // The connection stays usable for HTTP after a refusal.
        stream.write_all(head("8").as_bytes()).await.unwrap();
        let answer = read_until(&mut stream, "\r\n\r\n").await;
        assert!(answer.starts_with("HTTP/1.1 426 "), "{answer}");
        assert!(answer.contains("Sec-WebSocket-Version: 13\r\n"));
        let page = format!("GET / HTTP/1.1\r\nHost: {address}\r\n\r\n");
        stream.write_all(page.as_bytes()).await.unwrap();
        assert!(read_until(&mut stream, "page").await.contains(" 200 OK"));
        // A frame in the same packet as the request.
        let mut bytes = head("13").into_bytes();
        bytes.extend(b"\x81\x82\0\0\0\0hi");
        stream.write_all(&bytes).await.unwrap();
        let answer = read_until(&mut stream, "\r\n\r\n").await;
        assert!(answer.starts_with("HTTP/1.1 101 "), "{answer}");
        assert!(answer.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
        let mut socket = WebSocket::new(stream, Role::Client, Config::default(), vec![]).unwrap();
        assert_eq!(
            socket.recv().await.unwrap(),
            Some(Message::Text("hi".into()))
        );
        socket.close(None).await.unwrap();
    });
    assert_eq!(failed, 0);

    with_server(|address, _| async move {
        let stream = Stream::connect(address).await.unwrap();
        let request = ClientRequest::new(address.to_string(), "/echo").origin("http://evil");
        let result = connect(stream, &request, Config::default()).await;
        assert!(matches!(
            result,
            Err(Error::Handshake(HandshakeError::Status(403)))
        ));
    });
}
