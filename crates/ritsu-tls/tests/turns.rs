//! How much input one turn of the task takes, and how much may arrive without data.
//! The records without data are session tickets, key updates and empty records.
//! rustls does not send this many, so the server here seals its own.
mod common;
use common::*;
use ritsu::{
    future::try_join,
    io::{AsyncWrite, PollRead, PollState},
};
use ritsu_tls::{rustls, Acceptor, Connector, TlsStream};
use rustls::{
    crypto::{
        cipher::{AeadKey, Iv, MessageEncrypter, OutboundPlainMessage},
        tls13::OkmBlock,
    },
    version::TLS13,
    CipherSuite, ClientConfig, ContentType, KeyLog, ProtocolVersion, ServerConfig,
    SupportedCipherSuite, Tls13CipherSuite,
};
use std::{
    future::{poll_fn, Future},
    io,
    pin::pin,
    sync::{Arc, Mutex},
};

#[derive(Debug, Default)]
struct Secrets(Mutex<Vec<(String, Vec<u8>)>>);

impl KeyLog for Secrets {
    fn log(&self, label: &str, _: &[u8], secret: &[u8]) {
        let entry = (label.to_owned(), secret.to_owned());
        self.0.lock().unwrap().push(entry);
    }
}

/// Seals records with the keys that one side of a connection sends with.
struct Forger {
    suite: &'static Tls13CipherSuite,
    secret: OkmBlock,
    keys: Box<dyn MessageEncrypter>,
    sequence: u64,
}

impl Forger {
    fn new(suite: &'static Tls13CipherSuite, secret: OkmBlock) -> Self {
        let expander = suite.hkdf_provider.expander_for_okm(&secret);
        let (mut key, mut iv) = ([0; 32], [0; 12]);
        expander
            .expand_slice(&[&label(32, "key")], &mut key)
            .unwrap();
        expander.expand_slice(&[&label(12, "iv")], &mut iv).unwrap();
        drop(expander);
        Self {
            suite,
            secret,
            keys: suite.aead_alg.encrypter(AeadKey::from(key), Iv::new(iv)),
            sequence: 0,
        }
    }

    fn seal(&mut self, typ: ContentType, payload: &[u8]) -> Vec<u8> {
        let message = OutboundPlainMessage {
            typ,
            version: ProtocolVersion::TLSv1_3,
            payload: payload.into(),
        };
        let record = self.keys.encrypt(message, self.sequence).unwrap();
        self.sequence += 1;
        record.encode()
    }

    /// A KeyUpdate record without a request, after which the next keys apply.
    fn update(&mut self) -> Vec<u8> {
        let record = self.seal(ContentType::Handshake, &[24, 0, 0, 1, 0]);
        let expander = self.suite.hkdf_provider.expander_for_okm(&self.secret);
        let next = expander.expand_block(&[&label(48, "traffic upd")]);
        *self = Self::new(self.suite, next);
        record
    }
}

/// HkdfLabel of RFC 8446 section 7.1 with an empty context.
fn label(length: u8, text: &str) -> Vec<u8> {
    let mut info = vec![0, length, 6 + text.len() as u8];
    info.extend(b"tls13 ");
    info.extend(text.as_bytes());
    info.push(0);
    info
}

/// An established client, the raw pipe to it and the keys of its server.
async fn forged() -> (TlsStream<Pipe>, PipeReader, PipeWriter, Forger) {
    let ca = Authority::new();
    let mut provider = (*ritsu_tls::crypto_provider()).clone();
    let chosen = CipherSuite::TLS13_AES_256_GCM_SHA384;
    provider
        .cipher_suites
        .retain(|suite| suite.suite() == chosen);
    let suite = match provider.cipher_suites[0] {
        SupportedCipherSuite::Tls13(suite) => suite,
        _ => unreachable!(),
    };
    let provider = Arc::new(provider);
    let secrets = Arc::new(Secrets::default());
    let mut near = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&TLS13])
        .unwrap()
        .with_root_certificates(ca.roots())
        .with_no_client_auth();
    near.key_log = secrets.clone();
    let (chain, key) = ca.identity("localhost");
    let mut far = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    far.send_tls13_tickets = 0;
    let (a, b) = pipe(1 << 20, SMOOTH, SMOOTH);
    let connector = Connector::new(Arc::new(near));
    let acceptor = Acceptor::new(Arc::new(far));
    let (stream, peer) = try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
        .await
        .unwrap();
    let secret = {
        let secrets = secrets.0.lock().unwrap();
        let found = secrets
            .iter()
            .find(|(label, _)| label == "SERVER_TRAFFIC_SECRET_0");
        OkmBlock::new(&found.unwrap().1)
    };
    let (reader, writer) = peer.into_inner().unwrap();
    (stream, reader, writer, Forger::new(suite, secret))
}

/// Fifty tickets. Each has a lifetime, an age, no nonce, one byte and no extensions.
fn tickets(forger: &mut Forger) -> Vec<u8> {
    let ticket = [4, 0, 0, 14, 0, 0, 1, 0, 1, 1, 1, 1, 0, 0, 1, 9, 0, 0];
    forger.seal(ContentType::Handshake, &ticket.repeat(50))
}

/// The result of a future and how many polls it took.
async fn polls<F: Future>(future: F) -> (F::Output, usize) {
    let mut future = pin!(future);
    let mut count = 0;
    let output = poll_fn(|cx| {
        count += 1;
        future.as_mut().poll(cx)
    });
    (output.await, count)
}

#[test]
fn records_without_data_give_way_to_other_tasks() {
    run(async {
        for by_poll in [false, true] {
            let (mut stream, _reader, mut peer, mut forger) = forged().await;
            for _ in 0..100 {
                peer.write(&tickets(&mut forger)).await.unwrap();
            }
            let byte = forger.seal(ContentType::ApplicationData, b"a");
            peer.write(&byte).await.unwrap();
            // Everything has arrived, so only the length of a turn ends a poll.
            let mut got = [0; 9];
            let (count, turns) = if by_poll {
                let mut state = PollState::default();
                polls(poll_fn(|cx| stream.poll_read(&mut state, cx, &mut got))).await
            } else {
                polls(stream.read(&mut got)).await
            };
            assert_eq!(count.unwrap(), 1);
            assert!((6..=12).contains(&turns), "{turns}");
        }
    });
}

#[test]
fn records_without_data_are_limited_by_the_data() {
    run(async {
        let (mut stream, _reader, mut peer, mut forger) = forged().await;
        let mut data = vec![7; 16384];
        for _ in 0..400 {
            peer.write(&tickets(&mut forger)).await.unwrap();
            let record = forger.seal(ContentType::ApplicationData, &data);
            peer.write(&record).await.unwrap();
            stream.read_exact(&mut data).await.unwrap();
        }
        for _ in 0..400 {
            peer.write(&tickets(&mut forger)).await.unwrap();
        }
        let byte = forger.seal(ContentType::ApplicationData, b"a");
        peer.write(&byte).await.unwrap();
        // The failure stays.
        for _ in 0..2 {
            let error = stream.read(&mut data).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("too little data"), "{error}");
        }
        assert!(stream.write(b"b").await.is_err());
    });
}

/// rustls takes 32 key updates without data and 32 empty records in a row, but
/// each kind restarts the count of the other. Only the allowance ends this.
#[test]
fn key_updates_between_empty_records_are_limited() {
    run(async {
        // About 2,900 key updates use up the allowance.
        for (rounds, enough) in [(80, true), (100, false)] {
            let (mut stream, _reader, mut peer, mut forger) = forged().await;
            for _ in 0..rounds {
                for _ in 0..32 {
                    peer.write(&forger.update()).await.unwrap();
                }
                let empty = forger.seal(ContentType::ApplicationData, b"");
                peer.write(&empty).await.unwrap();
            }
            let byte = forger.seal(ContentType::ApplicationData, b"a");
            peer.write(&byte).await.unwrap();
            let (result, turns) = polls(stream.read(&mut [0; 9])).await;
            assert!(turns > 5, "{turns}");
            match result {
                Ok(count) => assert!(enough && count == 1),
                Err(error) => {
                    assert!(!enough, "{error}");
                    assert!(error.to_string().contains("too little data"), "{error}");
                }
            }
        }
    });
}

#[test]
fn a_handshake_of_many_records_completes() {
    run(async {
        let ca = Authority::new();
        let (mut chain, key) = ca.identity("localhost");
        chain.resize(30, chain[0].clone());
        let mut server = ServerConfig::builder_with_provider(ritsu_tls::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap();
        server.max_fragment_size = Some(32);
        let (a, b) = pipe(1 << 20, SMOOTH, SMOOTH);
        let connector = Connector::new(Arc::new(ca.client()));
        let acceptor = Acceptor::new(Arc::new(server));
        let pair = try_join(connector.connect(name("localhost"), a), acceptor.accept(b)).await;
        let (mut client, mut server) = pair.unwrap();
        server.write(b"a").await.unwrap();
        server.flush().await.unwrap();
        assert_eq!(client.read(&mut [0; 9]).await.unwrap(), 1);
    });
}
