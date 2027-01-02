//! HTTP, TLS and WebSocket of this repository on the tasks and streams of the new core, without
//! a change to them. Here and not in ritsu-core-proto, because TLS needs a C compiler.
#![cfg(unix)]
use ritsu_core_proto::{
    net::{TcpListener, TcpStream},
    runtime::{Builder, Spawner},
};
use ritsu_http::Phase;
use ritsu_http::{
    proto::{Headers, Method, Status},
    ClientConnection, ConnectionConfig, Exchange, Response, ServerConfig, ServerConnection,
};
use ritsu_tls::{Acceptor, Connector};
use ritsu_ws::{
    handshake::{ClientRequest, ServerOptions},
    CloseCode, CloseFrame, Config, Message,
};
use std::{
    future::Future,
    net::SocketAddr,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

#[path = "../../ritsu-tls/tests/common/mod.rs"]
mod tls;

const CONNECTIONS: usize = 8;

fn run(test: impl Future<Output = ()> + Send + 'static) {
    let (done, result) = mpsc::channel();
    let thread = thread::spawn(move || {
        let runtime = Builder::new(2).build().unwrap();
        runtime.block_on(runtime.spawn(test)).unwrap();
        done.send(()).unwrap();
    });
    if result.recv_timeout(Duration::from_secs(60)).is_err() {
        assert!(thread.is_finished(), "the test did not end");
        thread.join().unwrap();
    }
}

fn listen() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

fn connect(address: SocketAddr) -> TcpStream {
    TcpStream::from_std(std::net::TcpStream::connect(address).unwrap()).unwrap()
}

#[test]
fn http_requests_reuse_their_connections() {
    async fn handle(mut exchange: Exchange<TcpStream>) -> Result<(), ritsu_http::Error> {
        let body = exchange.read_to_end(1 << 20).await?.to_vec();
        exchange.respond(Response::new(Status::OK).body(body)).await
    }
    run(async {
        let spawner = Spawner::current().unwrap();
        let (listener, address) = listen();
        let server = spawner.spawn(async move {
            let spawner = Spawner::current().unwrap();
            loop {
                let stream = listener.accept().await.unwrap();
                let connection = ServerConnection::new(stream, ServerConfig::default());
                spawner
                    .spawn(async move { connection.run(&handle).await.unwrap() })
                    .detach();
            }
        });
        let clients: Vec<_> = (0..CONNECTIONS)
            .map(|id| {
                spawner.spawn(async move {
                    let config = ConnectionConfig::default();
                    let mut client = ClientConnection::new(connect(address), config);
                    let mut headers = Headers::new();
                    headers.append("Host", "a").unwrap();
                    for size in [0, 1, 1000, 200_000] {
                        let body = vec![id as u8; size];
                        let head = client
                            .send(&Method::Post, "/", &headers, body.clone())
                            .await;
                        assert_eq!(head.unwrap().status, Status::OK);
                        assert!(client.read_to_end(1 << 20).await.unwrap() == body);
                        assert!(client.is_reusable());
                    }
                })
            })
            .collect();
        for client in clients {
            client.await.unwrap();
        }
        drop(server);
    });
}

#[test]
fn expired_http_response_cannot_reuse_a_prototype_socket() {
    run(async {
        use ritsu_http::Error;

        let (listener, address) = listen();
        let spawner = Spawner::current().unwrap();
        let server = spawner.spawn(async move {
            let mut socket = listener.accept().await.unwrap();
            // Keep output open but never send a response to the first request.
            let mut input = Vec::new();
            let mut buf = [0; 256];
            loop {
                let count = socket.read(&mut buf).await.unwrap();
                if count == 0 {
                    break;
                }
                input.extend_from_slice(&buf[..count]);
            }
            assert!(input.starts_with(b"GET /first HTTP/1.1\r\n"));
            assert!(!input.windows(b"/retry".len()).any(|w| w == b"/retry"));
        });
        let mut config = ConnectionConfig::default();
        config.response_timeout = Duration::from_millis(10);
        let mut client = ClientConnection::new(connect(address), config);
        let host = Headers::from_pairs([("Host", "a")]).unwrap();
        let result = client.send(&Method::Get, "/first", &host, b"").await;
        assert!(
            matches!(result, Err(Error::Timeout(Phase::ResponseHead))),
            "{result:?}"
        );
        assert!(!client.is_reusable());
        let result = client.send(&Method::Get, "/retry", &host, b"").await;
        assert!(matches!(result, Err(Error::InvalidState(_))), "{result:?}");
        drop(client);
        server.await.unwrap();
    });
}

#[test]
fn websockets_run_over_tls() {
    run(async {
        let spawner = Spawner::current().unwrap();
        let authority = tls::Authority::new();
        let acceptor = Arc::new(Acceptor::new(Arc::new(authority.server("localhost"))));
        let connector = Arc::new(Connector::new(Arc::new(authority.client())));
        let (listener, address) = listen();
        let server = spawner.spawn(async move {
            let spawner = Spawner::current().unwrap();
            loop {
                let stream = listener.accept().await.unwrap();
                let acceptor = acceptor.clone();
                let echo = async move {
                    let stream = acceptor.accept(stream.into_split()).await.unwrap();
                    let options = ServerOptions::default();
                    let socket = ritsu_ws::accept(stream, &options, Config::default());
                    let mut socket = socket.await.unwrap();
                    while let Some(message) = socket.recv().await.unwrap() {
                        socket.send(&message).await.unwrap();
                    }
                };
                spawner.spawn(echo).detach();
            }
        });
        let clients: Vec<_> = (0..CONNECTIONS)
            .map(|id| {
                let connector = connector.clone();
                spawner.spawn(async move {
                    let stream = connect(address).into_split();
                    let stream = connector.connect(tls::name("localhost"), stream);
                    let request = ClientRequest::new("localhost", "/echo");
                    let config = Config::default();
                    let socket = ritsu_ws::connect(stream.await.unwrap(), &request, config);
                    let mut socket = socket.await.unwrap();
                    for size in [0, 1, 1000, 200_000] {
                        let message = Message::Binary(vec![id as u8; size]);
                        socket.send(&message).await.unwrap();
                        assert!(socket.recv().await.unwrap() == Some(message));
                    }
                    let status = CloseFrame::new(CloseCode::NORMAL, "done").unwrap();
                    socket.close(status).await.unwrap();
                })
            })
            .collect();
        for client in clients {
            client.await.unwrap();
        }
        drop(server);
    });
}
