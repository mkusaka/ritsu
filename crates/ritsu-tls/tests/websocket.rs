//! WebSocket connections over TLS on the loopback interface.
mod common;
use common::{name, run, Authority};
use ritsu::{
    future::{join, try_join},
    io::{Listener, Stream},
};
use ritsu_tls::{Acceptor, Connector, TlsStream};
use ritsu_ws::{
    accept, connect,
    handshake::{ClientRequest, OriginPolicy, Scheme, ServerOptions},
    CloseCode, CloseFrame, Config, Error, Message, WebSocket,
};
use std::sync::Arc;

type Secure = WebSocket<TlsStream<Stream>>;

async fn tls() -> (TlsStream<Stream>, TlsStream<Stream>) {
    let authority = Authority::new();
    let connector = Connector::new(Arc::new(authority.client()));
    let acceptor = Acceptor::new(Arc::new(authority.server("localhost")));
    let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let (client, (server, _)) = try_join(Stream::connect(address), listener.accept())
        .await
        .unwrap();
    try_join(
        connector.connect(name("localhost"), client),
        acceptor.accept(server),
    )
    .await
    .unwrap()
}

async fn sockets() -> (Secure, Secure) {
    let (client, server) = tls().await;
    let request = ClientRequest::new("localhost", "/").origin("https://localhost");
    let options = ServerOptions {
        origin: OriginPolicy::SameOrigin(Scheme::Https),
        hosts: vec!["localhost".into()],
        ..Default::default()
    };
    let (client, server) = join(
        connect(client, &request, Config::default()),
        accept(server, &options, Config::default()),
    )
    .await;
    (client.unwrap(), server.unwrap())
}

#[test]
fn echo_and_close_over_tls() {
    run(async {
        let (mut client, mut server) = sockets().await;
        let serve = async {
            while let Some(message) = server.recv().await? {
                server.send(&message).await?;
            }
            // Ends the wait of the client for the server to close.
            server.into_inner().shutdown().await?;
            Ok::<_, Error>(())
        };
        let talk = async {
            for size in [0, 1, 125, 126, 70_000, 1_000_000] {
                let message = Message::Binary(vec![size as u8; size]);
                client.send(&message).await?;
                assert!(client.recv().await? == Some(message));
            }
            client.close(CloseFrame::from(CloseCode::NORMAL)).await
        };
        try_join(serve, talk).await.unwrap();
    });
}

#[test]
fn a_dropped_tls_stream_is_not_a_close() {
    run(async {
        let (client, mut server) = sockets().await;
        drop(client);
        assert!(matches!(
            server.recv().await,
            Err(Error::Eof | Error::Io(_))
        ));
    });
}
