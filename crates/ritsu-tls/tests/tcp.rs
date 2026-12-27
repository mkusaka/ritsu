//! Real sockets on the loopback interface.
mod common;
use common::*;
use ritsu::{
    future::{join, try_join},
    io::{TcpListener, TcpStream, Transfer},
    time::timeout,
};
use ritsu_tls::{rustls, Acceptor, Connector, TlsStream};
use rustls::{pki_types::ServerName, CertificateError, ClientConfig, Error, ServerConfig};
use std::{io, net::Shutdown, sync::Arc, time::Duration};

type Results = (
    io::Result<TlsStream<TcpStream>>,
    io::Result<TlsStream<TcpStream>>,
);

async fn handshake(
    client: ClientConfig,
    server: ServerConfig,
    host: ServerName<'static>,
) -> Results {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let (stream, accepted) = try_join(TcpStream::connect(address), listener.accept())
        .await
        .unwrap();
    let connector = Connector::new(Arc::new(client));
    let acceptor = Acceptor::new(Arc::new(server));
    join(connector.connect(host, stream), acceptor.accept(accepted.0)).await
}

async fn pair() -> (TlsStream<TcpStream>, TlsStream<TcpStream>) {
    let ca = Authority::new();
    let (client, server) = handshake(ca.client(), ca.server("localhost"), name("localhost")).await;
    (client.unwrap(), server.unwrap())
}

fn certificate_error(result: io::Result<TlsStream<TcpStream>>) -> CertificateError {
    let error = result.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    match error.into_inner().unwrap().downcast::<Error>().map(|e| *e) {
        Ok(Error::InvalidCertificate(error)) => error,
        other => panic!("{other:?}"),
    }
}

#[test]
fn large_transfers_in_both_directions() {
    run(async {
        let (mut client, mut server) = pair().await;
        let data = pattern(8 << 20);
        let request = async {
            client.write_all(&data).await?;
            let mut answer = vec![0; data.len()];
            client.read_exact(&mut answer).await?;
            assert!(answer == data);
            client.shutdown().await?;
            assert_eq!(client.read(&mut [0]).await?, 0);
            Ok(())
        };
        let reply = async {
            let mut received = vec![0; data.len()];
            server.read_exact(&mut received).await?;
            assert!(received == data);
            server.write_all(&received).await?;
            assert_eq!(server.read(&mut [0]).await?, 0);
            server.shutdown().await
        };
        try_join(request, reply).await.unwrap();
    });
}

#[test]
fn expired_timeouts_do_not_disturb_a_transfer() {
    run(async {
        let (mut client, mut server) = pair().await;
        let data = pattern(4 << 20);
        let mut received = vec![0; data.len()];
        // Whether a given step expires depends on timing. The result does not.
        let step = Duration::from_micros(50);
        let send = async {
            let mut transfer = Transfer::new(&data[..]);
            while transfer.position() < data.len() {
                if let Ok(result) = timeout(step, transfer.write_all(&mut client)).await {
                    result?;
                }
            }
            client.shutdown().await
        };
        let receive = async {
            let mut transfer = Transfer::new(&mut received[..]);
            while transfer.position() < data.len() {
                if let Ok(result) = timeout(step, transfer.read_exact(&mut server)).await {
                    result?;
                }
            }
            assert_eq!(server.read(&mut [0]).await?, 0);
            Ok(())
        };
        try_join(send, receive).await.unwrap();
        assert!(received == data);
    });
}

#[test]
fn half_close_keeps_the_other_direction_open() {
    run(async {
        let (mut client, mut server) = pair().await;
        client.write_all(b"question").await.unwrap();
        client.shutdown().await.unwrap();
        // The TCP direction may end as well once close_notify is sent.
        let inner: &TcpStream = client.get_ref().as_ref();
        inner.shutdown(Shutdown::Write).unwrap();
        let mut question = [0; 8];
        server.read_exact(&mut question).await.unwrap();
        assert_eq!(server.read(&mut question).await.unwrap(), 0);
        server.write_all(b"answer").await.unwrap();
        server.shutdown().await.unwrap();
        let mut answer = [0; 6];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"answer");
        assert_eq!(client.read(&mut answer).await.unwrap(), 0);
    });
}

#[test]
fn a_truncated_connection_is_not_a_clean_end() {
    run(async {
        let (mut client, mut server) = pair().await;
        server.write_all(b"part").await.unwrap();
        server.flush().await.unwrap();
        let inner: &TcpStream = server.get_ref().as_ref();
        inner.shutdown(Shutdown::Write).unwrap();
        let mut part = [0; 4];
        client.read_exact(&mut part).await.unwrap();
        assert_eq!(&part, b"part");
        let error = client.read(&mut part).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    });
}

#[test]
fn a_wrong_host_name_is_refused() {
    run(async {
        let ca = Authority::new();
        for host in [
            name("other.test"),
            ServerName::try_from("127.0.0.1").unwrap(),
        ] {
            let (client, server) = handshake(ca.client(), ca.server("localhost"), host).await;
            assert!(matches!(
                certificate_error(client),
                CertificateError::NotValidForNameContext { .. }
            ));
            // The server learns the reason from the client's alert.
            let error = server.unwrap_err();
            assert!(error.to_string().contains("alert"), "{error}");
        }
    });
}

#[test]
fn an_unknown_authority_is_refused() {
    run(async {
        let client = Authority::new().client();
        let server = Authority::new().server("localhost");
        let (client, server) = handshake(client, server, name("localhost")).await;
        assert!(matches!(
            certificate_error(client),
            CertificateError::UnknownIssuer | CertificateError::BadSignature
        ));
        assert!(server.is_err());
    });
}

#[cfg(feature = "tls12")]
#[test]
fn tls12_works_end_to_end() {
    run(async {
        let ca = Authority::new();
        let client = ClientConfig::builder_with_provider(ritsu_tls::crypto_provider())
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_root_certificates(ca.roots())
            .with_no_client_auth();
        let results = handshake(client, ca.server("localhost"), name("localhost")).await;
        let (mut client, mut server) = (results.0.unwrap(), results.1.unwrap());
        assert_eq!(
            server.protocol_version(),
            Some(rustls::ProtocolVersion::TLSv1_2)
        );
        let mut received = [0; 4];
        client.write_all(b"ping").await.unwrap();
        client.shutdown().await.unwrap();
        server.read_exact(&mut received).await.unwrap();
        assert_eq!(&received, b"ping");
        assert_eq!(server.read(&mut received).await.unwrap(), 0);
    });
}
