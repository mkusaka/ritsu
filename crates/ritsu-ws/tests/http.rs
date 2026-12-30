//! A WebSocket endpoint behind ritsu-http.
mod common;
use common::run;
use ritsu::{
    future::{join, race},
    io::{TcpListener, TcpStream, Transfer},
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::{
    proto::Status, serve, ClientConnection, ConnectionConfig, Error as HttpError, Exchange,
    Response, ServeConfig,
};
use ritsu_ws::{
    connect,
    frame::Role,
    handshake::{ClientRequest, HandshakeError, ServerOptions},
    http, CloseCode, Config, Error, Message, WebSocket,
};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

async fn handle(mut exchange: Exchange<TcpStream>) -> Result<(), HttpError> {
    if exchange.request().path() != "/echo" {
        return exchange.respond(Response::text(Status::OK, "page")).await;
    }
    let mut options = ServerOptions::default();
    options.protocols = vec!["echo".into()];
    let shutdown = exchange.shutdown_token();
    let Ok(socket) = http::accept(exchange, &options, Config::default()).await? else {
        return Ok(());
    };
    Ok(echo(socket, shutdown).await?)
}

async fn echo(mut socket: WebSocket<TcpStream>, shutdown: CancellationToken) -> Result<(), Error> {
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
    socket.close(CloseCode::GOING_AWAY).await
}

/// Run a client against the server, then shut it down. Returns the number of
/// failed connections.
fn with_server<F: std::future::Future<Output = ()>>(
    client: impl FnOnce(SocketAddr, CancellationToken) -> F,
) -> usize {
    let runtime = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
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

async fn read_until(stream: &mut TcpStream, end: &str) -> String {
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
        let stream = TcpStream::connect(address).await.unwrap();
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
fn handed_out_websockets_outlive_the_http_admission_seat() {
    let runtime = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let mut config = ServeConfig::default();
    let limit = 2;
    let held = 2 * limit + 1;
    config.max_connections = limit;
    let monitor = config.monitor.clone();
    let stop = CancellationToken::new();
    let kept = Arc::new(Mutex::new(Vec::new()));
    let handoff = kept.clone();
    let handler = move |exchange: Exchange<TcpStream>| {
        let handoff = handoff.clone();
        async move {
            let Ok(socket) =
                http::accept(exchange, &ServerOptions::default(), Config::default()).await?
            else {
                return Err(HttpError::InvalidState("upgrade refused"));
            };
            handoff.lock().unwrap().push(socket);
            Ok(())
        }
    };
    run(async {
        let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
        let clients = async {
            let mut clients = Vec::new();
            let request = ClientRequest::new(address.to_string(), "/echo");
            for _ in 0..held {
                let tcp = TcpStream::connect(address).await.unwrap();
                clients.push(connect(tcp, &request, Config::default()).await.unwrap());
            }
            while monitor.stats().connections != 0 {
                ritsu::time::sleep(Duration::from_millis(1)).await;
            }
            assert_eq!(monitor.stats().total_connections, held as u64);
            stop.cancel();
            clients
        };
        let (report, mut clients) = join(serving, clients).await;
        let report = report.unwrap();
        assert_eq!(
            (report.accepted, report.failed, report.aborted),
            (held as u64, 0, 0)
        );
        assert_eq!(monitor.stats().connections, 0);
        let mut sockets = std::mem::take(&mut *kept.lock().unwrap());
        assert_eq!(sockets.len(), held);
        for client in &mut clients {
            // Ordering is irrelevant: every handed-out socket still carries data.
            client.send(&Message::Text("held".into())).await.unwrap();
        }
        for socket in &mut sockets {
            assert_eq!(
                socket.recv().await.unwrap(),
                Some(Message::Text("held".into()))
            );
        }
        println!("max_connections={limit}; handed-out live WebSockets={held}; HTTP connections=0");
    });
}

#[test]
fn a_refusal_is_an_ordinary_response_and_frames_may_come_early() {
    let failed = with_server(|address, _| async move {
        let mut stream = TcpStream::connect(address).await.unwrap();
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
        let stream = TcpStream::connect(address).await.unwrap();
        let request = ClientRequest::new(address.to_string(), "/echo").origin("http://evil");
        let result = connect(stream, &request, Config::default()).await;
        assert!(matches!(
            result,
            Err(Error::Handshake(HandshakeError::Status(403)))
        ));
    });
}

#[test]
fn a_pooled_client_connection_upgrades_after_a_refusal() {
    let failed = with_server(|address, _| async move {
        let stream = TcpStream::connect(address).await.unwrap();
        let connection = ClientConnection::new(stream, ConnectionConfig::default());
        let request = ClientRequest::new(address.to_string(), "/echo").protocol("echo");
        // The page answers 200 instead of switching.
        let page = ClientRequest::new(address.to_string(), "/");
        let answer = http::connect(connection, &page, Config::default()).await;
        let mut refused = answer.unwrap().unwrap_err();
        assert_eq!(refused.head.status, Status::OK);
        let body = refused.connection.read_to_end(100).await.unwrap();
        assert_eq!(body, b"page");
        // So does a refused origin, with the reason in the body.
        let foreign = request.clone().origin("http://evil");
        let answer = http::connect(*refused.connection, &foreign, Config::default()).await;
        let mut refused = answer.unwrap().unwrap_err();
        assert_eq!(refused.head.status.code(), 403);
        let body = refused.connection.read_to_end(100).await.unwrap();
        assert_eq!(body, b"origin refused\n");
        assert!(refused.connection.is_reusable());
        let answer = http::connect(*refused.connection, &request, Config::default()).await;
        let mut socket = answer.unwrap().unwrap();
        assert_eq!(socket.protocol(), Some("echo"));
        socket.send("hi").await.unwrap();
        assert_eq!(
            socket.recv().await.unwrap(),
            Some(Message::Text("hi".into()))
        );
        socket.close(CloseCode::NORMAL).await.unwrap();
    });
    assert_eq!(failed, 0);
}

#[test]
fn a_client_checks_the_answer_and_limits_the_wait() {
    run(async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let address = listener.local_addr().unwrap();
        let request = ClientRequest::new("a", "/");
        for silent in [false, true] {
            let stream = TcpStream::connect(address).await.unwrap();
            let (mut server, _) = listener.accept().await.unwrap();
            let connection = ClientConnection::new(stream, ConnectionConfig::default());
            let mut config = Config::default();
            config.handshake_timeout = silent.then_some(Duration::from_millis(30));
            let answer = async {
                read_until(&mut server, "\r\n\r\n").await;
                if !silent {
                    // The digest belongs to another key.
                    let answer = b"HTTP/1.1 101 \r\nUpgrade: websocket\r\n\
                        Connection: Upgrade\r\n\
                        Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n";
                    server.write_all(answer).await.unwrap();
                }
            };
            let client = http::connect(connection, &request, config);
            let error = join(client, answer).await.0.unwrap_err();
            let HttpError::Other(error) = error else {
                panic!("{error:?}");
            };
            let error = error.downcast_ref::<Error>().unwrap();
            assert_eq!(
                matches!(error, Error::HandshakeTimeout),
                silent,
                "{error:?}"
            );
        }
    });
}
