//! WebSocket connections over TLS on the loopback interface.
mod common;
use common::{name, run, Authority};
use ritsu::{
    future::{join, try_join},
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream},
};
use ritsu_tls::{Acceptor, Connector, TlsStream};
use ritsu_ws::{
    accept, connect,
    frame::Role,
    handshake::{ClientRequest, OriginPolicy, Scheme, ServerOptions},
    CloseCode, Config, Error, Message, WebSocket,
};
use std::{sync::Arc, time::Duration};

type Secure = WebSocket<TlsStream<TcpStream>>;

async fn tls() -> (TlsStream<TcpStream>, TlsStream<TcpStream>) {
    let authority = Authority::new();
    let connector = Connector::new(Arc::new(authority.client()));
    let acceptor = Acceptor::new(Arc::new(authority.server("localhost")));
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let (client, (server, _)) = try_join(TcpStream::connect(address), listener.accept())
        .await
        .unwrap();
    // A TLS server sends its session tickets before anything else. Without this,
    // Linux holds the server's next small record until they are acknowledged,
    // which the client may delay by 40 ms: most of the limits below.
    client.set_nodelay(true).unwrap();
    server.set_nodelay(true).unwrap();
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
    let mut options = ServerOptions::default();
    options.origin = OriginPolicy::SameOrigin(Scheme::Https);
    options.hosts = vec!["localhost".into()];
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
            client.close(CloseCode::NORMAL).await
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

fn big(byte: u8, size: usize) -> Message {
    Message::Binary(vec![byte; size])
}

#[test]
fn undivided_peers_queue_and_then_receive_large_messages() {
    run(async {
        let (mut client, mut server) = sockets().await;
        // More than both socket buffers hold.
        for size in [400_000, 8_000_000] {
            client.queue(&big(1, size)).unwrap();
            server.queue(&big(2, size)).unwrap();
            // A receive that got its message may leave output behind.
            let first = async {
                assert!(client.recv().await? == Some(big(2, size)));
                client.flush().await
            };
            let second = async {
                assert!(server.recv().await? == Some(big(1, size)));
                server.flush().await
            };
            try_join(first, second).await.unwrap();
        }
        // The same with sends that wait for each other.
        let size = 8_000_000;
        let first = async {
            client.send(&big(1, size)).await?;
            client.recv().await
        };
        let second = async {
            server.send(&big(2, size)).await?;
            server.recv().await
        };
        let (a, b) = try_join(first, second).await.unwrap();
        assert!(a == Some(big(2, size)) && b == Some(big(1, size)));
    });
}

#[test]
fn a_receive_does_not_wait_for_a_peer_that_does_not_read() {
    run(async {
        let (mut client, mut server) = sockets().await;
        client.send("hi").await.unwrap();
        server.queue(&big(3, 8_000_000)).unwrap();
        // The client is not polled here, so nothing takes the output.
        let received = server.recv().await.unwrap();
        assert_eq!(received, Some(Message::Text("hi".into())));
        client.send("again").await.unwrap();
        let received = server.recv().await.unwrap();
        assert_eq!(received, Some(Message::Text("again".into())));
        let (large, flushed) = join(client.recv(), server.flush()).await;
        flushed.unwrap();
        assert!(large.unwrap() == Some(big(3, 8_000_000)));
    });
}

#[test]
fn divided_tls_streams_carry_both_directions() {
    run(async {
        let (client, server) = sockets().await;
        let side = |socket: Secure, own: u8, other: u8| async move {
            let (mut receiver, mut sender) = socket.into_split(TlsStream::into_split);
            let send = async {
                for _ in 0..8 {
                    sender.send(&big(own, 1_000_000)).await?;
                }
                Ok(())
            };
            let receive = async {
                for _ in 0..8 {
                    assert!(receiver.recv().await? == Some(big(other, 1_000_000)));
                }
                Ok::<_, Error>(())
            };
            try_join(send, receive).await?;
            receiver.close(CloseCode::NORMAL).await
        };
        try_join(Box::pin(side(client, 1, 2)), Box::pin(side(server, 2, 1)))
            .await
            .unwrap();
    });
}

/// How a connection ends, seen from the tested side.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    PeerCloses,
    Violation,
    Silence,
    CloseUnanswered,
}

/// Read until the peer ends the TLS stream. An end without `close_notify` is an
/// error, because an attacker could have cut the connection.
async fn rest(stream: &mut TlsStream<TcpStream>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut piece = [0; 256];
    loop {
        match stream.read(&mut piece).await? {
            0 => return Ok(bytes),
            count => bytes.extend(&piece[..count]),
        }
    }
}

async fn finish<S: AsyncRead + AsyncWrite>(mut socket: WebSocket<S>, end: End, case: &str) {
    if end == End::CloseUnanswered {
        assert!(socket.close(None).await.is_err(), "{case}");
    } else {
        let result = socket.recv().await;
        assert_eq!(result.is_ok(), end == End::PeerCloses, "{case}: {result:?}");
    }
}

#[test]
fn every_end_of_a_websocket_ends_tls_properly() {
    for role in [Role::Server, Role::Client] {
        for divided in [false, true] {
            for end in [
                End::PeerCloses,
                End::Violation,
                End::Silence,
                End::CloseUnanswered,
            ] {
                run(Box::pin(async {
                    let (client, server) = tls().await;
                    let (mut peer, stream) = match role {
                        Role::Server => (client, server),
                        Role::Client => (server, client),
                    };
                    let mut config = Config::default();
                    config.idle_timeout = Some(Duration::from_millis(50));
                    config.close_timeout = Duration::from_millis(50);
                    config.server_close_timeout = Duration::from_millis(20);
                    let start = std::time::Instant::now();
                    let socket = WebSocket::new(stream, role, config, vec![]).unwrap();
                    let close: &[u8] = match role {
                        Role::Server => b"\x88\x80\0\0\0\0",
                        Role::Client => b"\x88\x00",
                    };
                    let other = async {
                        match end {
                            End::PeerCloses => peer.write_all(close).await.unwrap(),
                            End::Violation => peer.write_all(b"\xff").await.unwrap(),
                            End::Silence | End::CloseUnanswered => {}
                        }
                        peer.flush().await.unwrap();
                        rest(&mut peer).await
                    };
                    let case = format!("{role:?}, {end:?}, divided {divided}");
                    let this = async {
                        if divided {
                            let (mut receiver, _sender) = socket.into_split(TlsStream::into_split);
                            if end == End::CloseUnanswered {
                                assert!(receiver.close(None).await.is_err(), "{case}");
                            } else {
                                let result = receiver.recv().await;
                                let clean = result.is_ok();
                                assert_eq!(clean, end == End::PeerCloses, "{case}: {result:?}");
                            }
                        } else {
                            finish(socket, end, &case).await;
                        }
                    };
                    let (bytes, ()) = join(other, this).await;
                    if end == End::PeerCloses {
                        eprintln!("TIME {case}: {} us", start.elapsed().as_micros());
                    }
                    let bytes = bytes.unwrap_or_else(|error| panic!("{case}: {error}"));
                    // Silence has no close frame.
                    assert_eq!(bytes.is_empty(), end == End::Silence, "{case}");
                }));
            }
        }
    }
}
