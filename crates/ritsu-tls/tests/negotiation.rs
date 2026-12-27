mod common;
use common::*;
use ritsu::{
    future::{join, try_join},
    io::AsyncWrite,
};
use ritsu_tls::{rustls, Accepting, Acceptor, Connector};
use rustls::ProtocolVersion;
use std::{io, sync::Arc};

#[test]
fn alpn_sni_and_certificates_are_visible_to_both_peers() {
    run(async {
        let ca = Authority::new();
        let (chain, key) = ca.identity("client.test");
        let mut client =
            ritsu_tls::client_config_with_identity(ca.roots(), chain.clone(), key).unwrap();
        client.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let (server_chain, key) = ca.identity("localhost");
        let mut server =
            ritsu_tls::server_config_with_client_auth(server_chain.clone(), key, ca.roots())
                .unwrap();
        server.alpn_protocols = vec![b"http/1.1".to_vec()];

        let (a, b) = pipe(8192, SMOOTH, SMOOTH);
        let (client, server) = try_join(
            Connector::new(Arc::new(client)).connect(name("localhost"), a),
            Acceptor::new(Arc::new(server)).accept(b),
        )
        .await
        .unwrap();
        assert_eq!(client.alpn_protocol(), Some(&b"http/1.1"[..]));
        assert_eq!(server.alpn_protocol(), Some(&b"http/1.1"[..]));
        assert_eq!(client.peer_certificates(), Some(&server_chain[..]));
        assert_eq!(server.peer_certificates(), Some(&chain[..]));
        assert_eq!(server.server_name(), Some("localhost"));
        assert_eq!(client.server_name(), None);
        assert_eq!(client.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    });
}

#[test]
fn a_missing_protocol_in_common_fails_with_an_alert() {
    run(async {
        let ca = Authority::new();
        let mut client = ca.client();
        client.alpn_protocols = vec![b"h2".to_vec()];
        let mut server = ca.server("localhost");
        server.alpn_protocols = vec![b"http/1.1".to_vec()];
        let (a, b) = pipe(8192, SMOOTH, SMOOTH);
        let (client, server) = join(
            Connector::new(Arc::new(client)).connect(name("localhost"), a),
            Acceptor::new(Arc::new(server)).accept(b),
        )
        .await;
        assert_eq!(server.unwrap_err().kind(), io::ErrorKind::InvalidData);
        let error = client.unwrap_err().to_string();
        assert!(error.contains("NoApplicationProtocol"), "{error}");
    });
}

#[test]
fn the_client_hello_selects_a_configuration() {
    run(async {
        let ca = Authority::new();
        let first = Arc::new(ca.server("first.test"));
        let second = Arc::new(ca.server("second.test"));
        let mut client = ca.client();
        client.alpn_protocols = vec![b"probe".to_vec()];
        let connector = Connector::new(Arc::new(client));
        for (host, script) in [
            ("first.test", SMOOTH),
            ("second.test", SMOOTH),
            ("first.test", HOSTILE),
        ] {
            let (a, b) = pipe(8192, SMOOTH, script);
            let serve = async {
                let accepting = Accepting::read(b).await?;
                let hello = accepting.client_hello();
                let offers: Vec<_> = hello.alpn().unwrap().collect();
                assert_eq!(offers, [b"probe"]);
                let config = match hello.server_name() {
                    Some("first.test") => first.clone(),
                    Some("second.test") => second.clone(),
                    other => panic!("unexpected name {other:?}"),
                };
                let mut stream = accepting.accept(config).await?;
                stream.write_all(host.as_bytes()).await?;
                stream.shutdown().await
            };
            let ask = async {
                let mut stream = connector.connect(name(host), a).await?;
                let mut answer = vec![0; host.len()];
                stream.read_exact(&mut answer).await?;
                assert_eq!(answer, host.as_bytes());
                // Stay connected until the server has said goodbye.
                assert_eq!(stream.read(&mut answer).await?, 0);
                Ok(())
            };
            try_join(serve, ask).await.unwrap();
        }
    });
}

#[test]
fn plain_text_is_answered_with_an_alert() {
    run(async {
        let ca = Authority::new();
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        for early in [false, true] {
            let (mut a, b) = pipe(8192, SMOOTH, SMOOTH);
            a.write(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
            let tap = b.outgoing();
            let error = if early {
                Accepting::read(b).await.map(drop).unwrap_err()
            } else {
                acceptor.accept(b).await.map(drop).unwrap_err()
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            // One fatal alert record.
            assert_eq!(tap.buffered(), 7);
        }
    });
}

#[test]
fn eof_during_a_handshake_is_unexpected() {
    run(async {
        let ca = Authority::new();
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        let connector = Connector::new(Arc::new(ca.client()));
        let (a, b) = pipe(8192, SMOOTH, SMOOTH);
        drop(a);
        let error = acceptor.accept(b).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        let (a, b) = pipe(8192, SMOOTH, SMOOTH);
        drop(a);
        let error = Accepting::read(b).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        let (a, b) = pipe(8192, SMOOTH, SMOOTH);
        b.outgoing().close();
        let error = connector.connect(name("localhost"), a).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        drop(b);
    });
}

#[test]
fn early_data_configurations_are_refused() {
    run(async {
        let ca = Authority::new();
        let mut config = ca.server("localhost");
        config.max_early_data_size = 1024;
        let (_a, b) = pipe(8192, SMOOTH, SMOOTH);
        let error = Acceptor::new(Arc::new(config)).accept(b).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    });
}

/// Public servers cannot be contacted here, but a private authority must be
/// unknown to both stores.
#[cfg(any(feature = "webpki-roots", feature = "platform-verifier"))]
#[test]
fn public_trust_stores_reject_a_private_authority() {
    #[allow(clippy::vec_init_then_push)]
    let configs = {
        let mut configs = Vec::new();
        #[cfg(feature = "webpki-roots")]
        configs.push(ritsu_tls::webpki_client_config().unwrap());
        #[cfg(feature = "platform-verifier")]
        configs.push(ritsu_tls::platform_client_config().unwrap());
        configs
    };
    run(async {
        let acceptor = Acceptor::new(Arc::new(Authority::new().server("localhost")));
        for config in configs {
            let (a, b) = pipe(8192, SMOOTH, SMOOTH);
            let connector = Connector::new(Arc::new(config));
            let (client, server) =
                join(connector.connect(name("localhost"), a), acceptor.accept(b)).await;
            assert_eq!(client.unwrap_err().kind(), io::ErrorKind::InvalidData);
            assert!(server.is_err());
        }
    });
}

#[test]
fn debug_output_leaves_out_the_configuration() {
    let authority = Authority::new();
    let (chain, key) = authority.identity("localhost");
    let mut server = ritsu_tls::server_config(chain.clone(), key.clone_key()).unwrap();
    server.alpn_protocols = vec![b"h2".to_vec()];
    let client =
        ritsu_tls::client_config_with_identity(authority.roots(), chain.clone(), key).unwrap();
    let acceptor = format!("{:?}", ritsu_tls::Acceptor::new(Arc::new(server)));
    assert_eq!(acceptor, r#"Acceptor { alpn: ["h2"], .. }"#);
    let connector = format!("{:?}", ritsu_tls::Connector::new(Arc::new(client)));
    assert_eq!(connector, "Connector { alpn: [], .. }");
}
