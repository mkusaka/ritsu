//! Client authentication and session resumption.
mod common;
use common::*;
use ritsu::future::{join, try_join};
use ritsu_tls::{
    client_config_with_identity, rustls, server_config_with_client_auth, Acceptor, Connector,
    TlsStream,
};
use rustls::{ClientConfig, HandshakeKind, RootCertStore, ServerConfig};
use std::{io, sync::Arc};

struct Peers {
    connector: Connector,
    acceptor: Acceptor,
}

impl Peers {
    fn new(client: ClientConfig, server: ServerConfig) -> Self {
        Self {
            connector: Connector::new(Arc::new(client)),
            acceptor: Acceptor::new(Arc::new(server)),
        }
    }

    /// Connect and exchange one byte in each direction. The client has then
    /// read any session tickets.
    async fn meet(&self) -> io::Result<(TlsStream<Pipe>, TlsStream<Pipe>)> {
        let (a, b) = pipe(16 * 1024, SMOOTH, SMOOTH);
        let client = async {
            let mut stream = self.connector.connect(name("localhost"), a).await?;
            stream.write_all(b"?").await?;
            stream.read_exact(&mut [0]).await?;
            Ok(stream)
        };
        let server = async {
            let mut stream = self.acceptor.accept(b).await?;
            stream.read_exact(&mut [0]).await?;
            stream.write_all(b"!").await?;
            stream.flush().await?;
            Ok(stream)
        };
        try_join(client, server).await
    }

    async fn kind(&self) -> HandshakeKind {
        let (client, server) = self.meet().await.unwrap();
        assert_eq!(client.handshake_kind(), server.handshake_kind());
        client.handshake_kind().unwrap()
    }
}

fn mutual_server(ca: &Authority) -> ServerConfig {
    let (chain, key) = ca.identity("localhost");
    server_config_with_client_auth(chain, key, ca.roots()).unwrap()
}

#[test]
fn a_client_without_an_acceptable_certificate_is_refused() {
    run(async {
        let ca = Authority::new();
        let (chain, key) = Authority::new().identity("intruder.test");
        let intruder = client_config_with_identity(ca.roots(), chain, key).unwrap();
        for client in [ca.client(), intruder] {
            let peers = Peers::new(client, mutual_server(&ca));
            let (a, b) = pipe(16 * 1024, SMOOTH, SMOOTH);
            // With TLS 1.3 the client finishes first and learns of the
            // rejection when it reads.
            let client = async {
                let mut stream = peers.connector.connect(name("localhost"), a).await?;
                stream.read(&mut [0]).await
            };
            let (client, server) = join(client, peers.acceptor.accept(b)).await;
            assert_eq!(server.unwrap_err().kind(), io::ErrorKind::InvalidData);
            let error = client.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("alert"), "{error}");
        }
    });
}

#[test]
fn client_authentication_needs_roots() {
    let (chain, key) = Authority::new().identity("localhost");
    assert!(server_config_with_client_auth(chain, key, RootCertStore::empty()).is_err());
}

#[test]
fn a_second_connection_resumes_the_session() {
    run(async {
        let ca = Authority::new();
        let peers = Peers::new(ca.client(), ca.server("localhost"));
        assert_eq!(peers.kind().await, HandshakeKind::Full);
        for _ in 0..3 {
            assert_eq!(peers.kind().await, HandshakeKind::Resumed);
        }
    });
}

#[cfg(feature = "tls12")]
#[test]
fn tls12_sessions_resume() {
    run(async {
        let ca = Authority::new();
        let client = ClientConfig::builder_with_provider(ritsu_tls::crypto_provider())
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_root_certificates(ca.roots())
            .with_no_client_auth();
        let peers = Peers::new(client, ca.server("localhost"));
        assert_eq!(peers.kind().await, HandshakeKind::Full);
        assert_eq!(peers.kind().await, HandshakeKind::Resumed);
    });
}

#[test]
fn an_unknown_session_falls_back_to_a_full_handshake() {
    run(async {
        let ca = Authority::new();
        let mut peers = Peers::new(ca.client(), ca.server("localhost"));
        assert_eq!(peers.kind().await, HandshakeKind::Full);
        // As after a restart of the server.
        peers.acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        assert_eq!(peers.kind().await, HandshakeKind::Full);
        assert_eq!(peers.kind().await, HandshakeKind::Resumed);
    });
}

#[test]
fn a_resumed_session_keeps_the_client_identity() {
    run(async {
        let ca = Authority::new();
        let (chain, key) = ca.identity("client.test");
        let client = client_config_with_identity(ca.roots(), chain.clone(), key).unwrap();
        let peers = Peers::new(client, mutual_server(&ca));
        for kind in [HandshakeKind::Full, HandshakeKind::Resumed] {
            let (client, server) = peers.meet().await.unwrap();
            assert_eq!(server.handshake_kind(), Some(kind));
            assert_eq!(server.peer_certificates(), Some(&chain[..]));
            assert!(client.peer_certificates().is_some());
        }
    });
}
