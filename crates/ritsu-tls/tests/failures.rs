//! Peers that leave early, oversized messages and exhausted keys.
mod common;
use common::*;
use ritsu::{
    future::{join, try_join},
    io::{AsyncWrite, OwnedReadHalf, TcpListener, TcpStream},
};
use ritsu_tls::{rustls, Accepting, Acceptor, Connector};
use std::{io, sync::Arc};

fn hello(ca: &Authority) -> Vec<u8> {
    let config = Arc::new(ca.client());
    let mut conn = rustls::ClientConnection::new(config, name("localhost")).unwrap();
    let mut hello = Vec::new();
    conn.write_tls(&mut hello).unwrap();
    hello
}

#[test]
fn an_oversized_client_hello_is_answered_with_an_alert() {
    // One handshake message of the largest accepted length, never finished.
    let mut message = vec![1, 0, 0xff, 0xff];
    message.resize(0x1_0000 + 8192, 0);
    let mut flood = Vec::new();
    for part in message.chunks(8192) {
        flood.extend([22, 3, 1]);
        flood.extend((part.len() as u16).to_be_bytes());
        flood.extend(part);
    }
    run(async {
        let acceptor = Acceptor::new(Arc::new(Authority::new().server("localhost")));
        for early in [false, true] {
            let (mut a, b) = pipe(1 << 20, SMOOTH, SMOOTH);
            a.write(&flood).await.unwrap();
            let tap = b.outgoing();
            let error = if early {
                Accepting::read(b).await.map(drop).unwrap_err()
            } else {
                acceptor.accept(b).await.map(drop).unwrap_err()
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.get_ref().unwrap().is::<rustls::Error>(), "{error}");
            assert_eq!(tap.buffered(), 7, "{error}");
        }
    });
}

#[test]
fn a_client_may_leave_right_after_its_request() {
    run(async {
        let ca = Authority::new();
        let connector = Connector::new(Arc::new(ca.client()));
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        let (a, b) = pipe(16 * 1024, SMOOTH, SMOOTH);
        let client = async {
            let mut stream = connector.connect(name("localhost"), a).await?;
            stream.write_all(b"fire and forget").await?;
            stream.shutdown().await
            // Dropped before the server has sent its session tickets.
        };
        let server = async {
            let mut stream = acceptor.accept(b).await?;
            let mut request = [0; 15];
            stream.read_exact(&mut request).await?;
            assert_eq!(&request, b"fire and forget");
            assert_eq!(stream.read(&mut request).await?, 0);
            Ok(())
        };
        try_join(client, server).await.unwrap();
    });
}

#[test]
fn accept_does_not_wait_until_tickets_are_taken() {
    run(async {
        let ca = Authority::new();
        let connector = Connector::new(Arc::new(ca.client()));
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        let (a, b) = pipe(64, SMOOTH, SMOOTH);
        let (mut client, mut server) =
            try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
                .await
                .unwrap();
        // The client writes without reading, although both pipes are full.
        let sent = pattern(5_000);
        let mut received = vec![0; sent.len()];
        let send = async {
            client.write_all(&sent).await?;
            client.flush().await
        };
        try_join(send, server.read_exact(&mut received))
            .await
            .unwrap();
        assert!(received == sent);
    });
}

#[test]
fn the_alert_of_a_vanished_peer_explains_a_failed_handshake() {
    run(async {
        let ca = Authority::new();
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        let (mut a, b) = pipe(16 * 1024, SMOOTH, SMOOTH);
        a.write(&hello(&ca)).await.unwrap();
        // Fatal handshake_failure.
        a.write(&[21, 3, 3, 0, 2, 2, 40]).await.unwrap();
        drop(a);
        let error = acceptor.accept(b).await.unwrap_err();
        assert!(error.to_string().contains("HandshakeFailure"), "{error}");
        // Without an explanation, the failed write is reported.
        let (mut a, b) = pipe(16 * 1024, SMOOTH, SMOOTH);
        a.write(&hello(&ca)).await.unwrap();
        drop(a);
        let error = acceptor.accept(b).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    });
}

#[cfg(feature = "tls12")]
#[test]
fn exhausted_tls12_keys_end_the_stream_cleanly() {
    use rustls::{SupportedCipherSuite, Tls12CipherSuite};
    const LIMIT: u64 = 8;
    let mut provider = (*ritsu_tls::crypto_provider()).clone();
    provider.cipher_suites = provider
        .cipher_suites
        .iter()
        .filter_map(|suite| match suite {
            SupportedCipherSuite::Tls12(suite) => Some(*suite),
            _ => None,
        })
        .map(|suite| {
            let common = rustls::CipherSuiteCommon {
                suite: suite.common.suite,
                hash_provider: suite.common.hash_provider,
                confidentiality_limit: LIMIT,
            };
            let suite = Tls12CipherSuite {
                common,
                prf_provider: suite.prf_provider,
                kx: suite.kx,
                sign: suite.sign,
                aead_alg: suite.aead_alg,
            };
            SupportedCipherSuite::Tls12(Box::leak(Box::new(suite)))
        })
        .collect();
    run(async {
        let ca = Authority::new();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_root_certificates(ca.roots())
            .with_no_client_auth();
        let connector = Connector::new(Arc::new(config));
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        let (a, b) = pipe(16 * 1024, SMOOTH, SMOOTH);
        let (mut client, mut server) =
            try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
                .await
                .unwrap();
        let outgoing = client.get_ref().outgoing();
        let (_idle, writer) = client.split();
        let mut accepted = 0;
        let error = loop {
            let before = outgoing.buffered();
            match writer.write(b"x").await {
                Ok(count) => accepted += count,
                Err(error) => {
                    assert!(outgoing.buffered() > before, "close not sent on rejection");
                    break error;
                }
            }
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!((1..=LIMIT as usize).contains(&accepted), "{accepted}");
        // The peer learns of the end although nothing polls the client again.
        let mut received = vec![0; accepted];
        server.read_exact(&mut received).await.unwrap();
        assert_eq!(server.read(&mut received).await.unwrap(), 0);
    });
}

#[test]
fn a_socket_survives_the_end_of_tls() {
    run(async {
        let ca = Authority::new();
        let connector = Connector::new(Arc::new(ca.client()));
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let address = listener.local_addr().unwrap();
        let (a, b) = try_join(TcpStream::connect(address), listener.accept())
            .await
            .unwrap();
        let (mut client, mut server) = try_join(
            connector.connect(name("localhost"), a),
            acceptor.accept(b.0),
        )
        .await
        .unwrap();
        for stream in [&mut client, &mut server] {
            stream.shutdown().await.unwrap();
        }
        let (mut c, mut s) = ([0], [0]);
        let ends = join(client.read(&mut c), server.read(&mut s)).await;
        assert_eq!((ends.0.unwrap(), ends.1.unwrap()), (0, 0));
        let mut plain = [client, server].map(|stream| {
            let (reader, writer) = stream.into_inner().unwrap();
            OwnedReadHalf::reunite(reader, writer).unwrap()
        });
        plain[0].write_all(b"plain").await.unwrap();
        let mut text = [0; 5];
        plain[1].read_exact(&mut text).await.unwrap();
        assert_eq!(&text, b"plain");
    });
}

#[test]
fn into_inner_refuses_while_records_are_pending() {
    run(async {
        let ca = Authority::new();
        let connector = Connector::new(Arc::new(ca.client()));
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (mut client, mut server) =
            try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
                .await
                .unwrap();
        let data = pattern(20_000);
        assert_eq!(client.write(&data).await.unwrap(), data.len());
        let mut client = client.into_inner().map(drop).unwrap_err();
        let mut received = vec![0; data.len()];
        try_join(client.flush(), server.read_exact(&mut received))
            .await
            .unwrap();
        assert!(received == data);
        assert!(client.into_inner().is_ok());
    });
}
