//! Exercise the README functions that a doctest by itself only defines.
use ritsu::{
    future::join,
    io::{TcpListener, TcpStream},
};
use ritsu_http::{Error, Exchange, ServerConnection};
use ritsu_ws::{accept, connect, handshake::ClientRequest, Config, Message, WebSocket};
use std::{future::Future, sync::Arc};

mod snippets;
#[path = "../crates/ritsu-tls/tests/common/mod.rs"]
mod tls;

fn bind() -> TcpListener {
    TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap()
}

async fn serve<F: Future<Output = Result<(), Error>>>(
    listener: &TcpListener,
    handler: impl Fn(Exchange<TcpStream>) -> F,
) {
    ServerConnection::new(listener.accept().await.unwrap().0, Default::default())
        .run(&handler)
        .await
        .unwrap();
}

async fn request<F: Future<Output = Result<(), Error>>>(
    handler: impl Fn(Exchange<TcpStream>) -> F,
    expected: &[u8],
) {
    let listener = bind();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (_, body) = join(serve(&listener, handler), snippets::fetch::get(&url)).await;
    assert_eq!(body.unwrap(), expected);
}

async fn http() {
    request(snippets::hello::hello, b"received 0 bytes\n").await;
    request(snippets::quota::quota, b"42").await;
    request(
        |mut ex| async move {
            let fs = ritsu::fs::FileSystem::shared();
            let mut file = fs.create("body").await?;
            snippets::download::upload(&mut ex, &mut file).await?;
            file.write_all(b"done".to_vec()).await?;
            file.close().await?;
            snippets::download::download(ex, fs.open("body").await?).await
        },
        b"done",
    )
    .await;
}

async fn secure() {
    let ca = tls::Authority::new();
    let listener = bind();
    let stream = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (response, server) = join(
        snippets::ask::ask(stream, Arc::new(ca.client())),
        snippets::ask::answer(listener, Arc::new(ca.server("example.com"))),
    )
    .await;
    server.unwrap();
    assert_eq!(response.unwrap(), b"answer");
}

async fn peer(listener: &TcpListener) -> WebSocket<TcpStream> {
    let stream = listener.accept().await.unwrap().0;
    accept(stream, &Default::default(), Config::default())
        .await
        .unwrap()
}

async fn websocket(listener: &TcpListener) -> WebSocket<TcpStream> {
    let addr = listener.local_addr().unwrap();
    let request = ClientRequest::new(addr.to_string(), "/");
    connect(
        TcpStream::connect(addr).await.unwrap(),
        &request,
        Config::default(),
    )
    .await
    .unwrap()
}

async fn sockets() {
    let listener = bind();
    for upgrade in [false, true] {
        let server = async {
            if upgrade {
                serve(&listener, snippets::echo::echo).await;
            } else {
                snippets::serve_one::serve_one(&listener).await.unwrap();
            }
        };
        let client = async {
            let mut socket = websocket(&listener).await;
            socket.send("hi").await.unwrap();
            assert_eq!(
                socket.recv().await.unwrap(),
                Some(Message::Text("hi".into()))
            );
            socket.close(None).await.unwrap();
        };
        join(server, client).await;
    }
    let client = async {
        snippets::exchange::exchange(websocket(&listener).await)
            .await
            .unwrap()
    };
    let server = async {
        let mut socket = peer(&listener).await;
        assert_eq!(
            socket.recv().await.unwrap(),
            Some(Message::Text("one way".into()))
        );
        socket.close(None).await.unwrap();
    };
    join(server, client).await;
}

fn main() {
    ritsu::LocalExecutor::new().run_until(async {
        http().await;
        secure().await;
        sockets().await;
        // Serve one local case to the packaged conformance client.
        let listener = bind();
        println!("Listening on ws://{}", listener.local_addr().unwrap());
        let mut count = peer(&listener).await;
        count.send("1").await.unwrap();
        assert!(count.recv().await.unwrap().is_none());
        let mut case = peer(&listener).await;
        case.send("x").await.unwrap();
        assert_eq!(case.recv().await.unwrap(), Some(Message::Text("x".into())));
        case.close(None).await.unwrap();
        assert!(peer(&listener).await.recv().await.unwrap().is_none());
    });
}
