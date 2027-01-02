//! Real sockets on several workers.
mod common;
use common::{run, Rng};
use ritsu::{
    future::try_join,
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream},
    Runtime,
};
use ritsu_ws::{
    accept, connect, frame::Role, handshake::ClientRequest, handshake::ServerOptions, CloseCode,
    CloseFrame, Config, Error, Message, WebSocket,
};
use std::{
    net::SocketAddr,
    num::NonZeroUsize,
    time::{Duration, Instant},
};

const CONNECTIONS: usize = 48;
const MESSAGES: usize = 30;

/// Return the number of echoed messages and how the connection ended.
async fn echo(stream: TcpStream) -> (usize, Result<(), Error>) {
    let mut count = 0;
    let result = async {
        let mut socket = accept(stream, &ServerOptions::default(), Config::default()).await?;
        while let Some(message) = socket.recv().await? {
            socket.send(&message).await?;
            count += 1;
        }
        Ok(())
    }
    .await;
    (count, result)
}

async fn open(address: SocketAddr, config: Config) -> WebSocket<TcpStream> {
    let stream = TcpStream::connect(address).await.unwrap();
    let request = ClientRequest::new(address.to_string(), "/echo");
    connect(stream, &request, config).await.unwrap()
}

fn message(rng: &mut Rng) -> Message {
    let size = if rng.chance(10) {
        rng.below(100_000)
    } else {
        rng.below(300)
    };
    if rng.chance(2) {
        Message::Text(rng.text(size))
    } else {
        Message::Binary(rng.bytes(size))
    }
}

#[test]
fn many_concurrent_connections() {
    let rt = Runtime::new(3, 4 * CONNECTIONS).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let mut servers = rt.group();
    let mut clients = rt.group();
    for id in 0..CONNECTIONS {
        clients
            .spawn(async move {
                let mut rng = Rng::new(id as u64);
                let mut config = Config::default();
                config.fragment_size = NonZeroUsize::new(rng.below(3) * 1_000);
                config.ping_interval = rng.chance(2).then_some(Duration::from_millis(1));
                let mut socket = open(address, config).await;
                for _ in 0..MESSAGES {
                    let message = message(&mut rng);
                    socket.send(&message).await.unwrap();
                    assert!(socket.recv().await.unwrap() == Some(message));
                }
                // Every fourth client vanishes without a close frame.
                if !id.is_multiple_of(4) {
                    let status = CloseFrame::new(CloseCode::NORMAL, id.to_string()).unwrap();
                    socket.close(status).await.unwrap();
                }
            })
            .unwrap();
    }
    let mut clean = 0;
    run(async {
        for _ in 0..CONNECTIONS {
            let (stream, _) = listener.accept().await.unwrap();
            servers.spawn(echo(stream)).unwrap();
        }
        for client in clients.join_all().await {
            client.unwrap();
        }
        for server in servers.join_all().await {
            let (count, result) = server.unwrap();
            assert_eq!(count, MESSAGES);
            match result {
                Ok(()) => clean += 1,
                // A reset instead of EOF depends on unread pings or pongs.
                Err(error) => assert!(matches!(error, Error::Eof | Error::Io(_)), "{error:?}"),
            }
        }
    });
    assert_eq!(clean, CONNECTIONS - CONNECTIONS.div_ceil(4));
    rt.shutdown();
}

/// Both sides send far more than the socket buffers hold before they receive
/// everything, on different workers.
fn exchange<S, R, W>(client: S, server: S, split: fn(S) -> (R, W))
where
    S: AsyncRead + AsyncWrite + 'static,
    R: AsyncRead + 'static,
    W: AsyncWrite + 'static,
{
    let rt = Runtime::new(2, 8).unwrap();
    let mut sides = rt.group();
    for (stream, role, own, other) in [(client, Role::Client, 1, 2), (server, Role::Server, 2, 1)] {
        let socket = WebSocket::new(stream, role, Config::default(), vec![]).unwrap();
        let (mut receiver, mut sender) = socket.into_split(split);
        let side = async move {
            let send = async {
                for index in 0..20 {
                    sender.send(&vec![own; 100_000 + index][..]).await?;
                }
                Ok(())
            };
            let receive = async {
                for index in 0..20 {
                    let expected = Message::Binary(vec![other; 100_000 + index]);
                    assert!(receiver.recv().await? == Some(expected));
                }
                Ok::<_, Error>(())
            };
            try_join(send, receive).await.unwrap();
            // A close refuses later messages of the peer, so it comes last.
            receiver.close(CloseCode::NORMAL).await.unwrap();
        };
        assert!(sides.spawn(side).is_ok());
    }
    run(async {
        for side in sides.join_all().await {
            side.unwrap();
        }
    });
    rt.shutdown();
}

#[test]
fn divided_sockets_exchange_in_both_directions() {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let (client, (server, _)) =
        run(try_join(TcpStream::connect(address), listener.accept())).unwrap();
    exchange(client, server, TcpStream::into_split);
    #[cfg(unix)]
    {
        use ritsu::io::UnixStream;
        let (client, server) = UnixStream::pair().unwrap();
        exchange(client, server, UnixStream::into_split);
    }
}

#[test]
fn tcp_split_sends_and_receives() {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    run(async {
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            let (count, result) = echo(stream).await;
            assert_eq!(count, 1);
            result
        };
        let client = async {
            let (mut receiver, mut sender) =
                open(address, Config::default()).await.into_tcp_split();
            let ((), received) = try_join(sender.send("hello"), receiver.recv()).await?;
            assert_eq!(received, Some(Message::Text("hello".into())));
            receiver.close(CloseCode::NORMAL).await
        };
        try_join(server, client).await.unwrap();
    });
}

#[test]
fn a_violation_reaches_the_peer_before_the_socket_is_discarded() {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    run(async {
        let (mut peer, (stream, _)) = try_join(TcpStream::connect(address), listener.accept())
            .await
            .unwrap();
        let mut server = WebSocket::new(stream, Role::Server, Config::default(), vec![]).unwrap();
        // Unread input would turn the end into a reset.
        peer.write_all(&[0xff; 60_000]).await.unwrap();
        assert!(matches!(server.recv().await, Err(Error::Protocol(_))));
        let end = Instant::now() + Duration::from_secs(20);
        let close = server.into_inner().close_gracefully(1 << 20, end);
        let read = async {
            let mut bytes = Vec::<u8>::new();
            let mut piece = [0; 64];
            loop {
                match peer.read(&mut piece).await? {
                    0 => break,
                    count => bytes.extend(&piece[..count]),
                }
            }
            drop(peer);
            Ok::<_, std::io::Error>(bytes)
        };
        let (bytes, _) = try_join(read, close).await.unwrap();
        assert_eq!(bytes, b"\x88\x02\x03\xea");
    });
}

#[test]
fn stopping_the_server_ends_waiting_clients() {
    let rt = Runtime::new(2, 32).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let mut servers = rt.group();
    run(async {
        let mut clients = Vec::new();
        for _ in 0..8 {
            let accepting = async {
                let (stream, _) = listener.accept().await.unwrap();
                servers.spawn(echo(stream)).unwrap();
            };
            let (client, ()) =
                ritsu::future::join(open(address, Config::default()), accepting).await;
            clients.push(client);
        }
        servers.abort_all();
        for result in servers.join_all().await {
            assert!(result.is_err());
        }
        for mut client in clients {
            assert!(matches!(
                client.recv().await,
                Err(Error::Eof | Error::Io(_))
            ));
        }
    });
    rt.shutdown();
}
