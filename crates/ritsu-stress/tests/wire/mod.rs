//! A stream that moves random pieces, and certificates.
#![allow(dead_code)]

use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_stress::chaos::pause;
use ritsu_stress::socket::{Socket, SocketReader, SocketWriter};
use ritsu_stress::Rng;
use ritsu_tls::rustls::{
    pki_types::{PrivatePkcs8KeyDer, ServerName},
    RootCertStore,
};
use ritsu_tls::{Acceptor, Connector, Transport};
use std::{
    io,
    sync::{Arc, OnceLock},
};

/// Moves at most a random number of bytes per call and suspends at random,
/// always before the inner call, so a dropped call has no effect.
pub struct Choppy<S> {
    pub inner: S,
    rng: Rng,
    limit: usize,
}
impl<S> Choppy<S> {
    pub fn new(inner: S, rng: &mut Rng) -> Self {
        let mut rng = rng.fork();
        // Some streams are very slow and some are not limited.
        let limit = [200, 1_000, 10_000, usize::MAX / 2][rng.below(4)];
        Self { inner, rng, limit }
    }
    fn next(&mut self, len: usize) -> (usize, usize) {
        let polls = if self.rng.chance(20) {
            self.rng.range(1, 3)
        } else {
            0
        };
        let most = len.min(self.limit).max(1);
        (polls, self.rng.range(1, most).min(len))
    }
    /// Give the parts of a divided stream the same behavior.
    pub fn divide<R, W>(mut self, split: impl FnOnce(S) -> (R, W)) -> (Choppy<R>, Choppy<W>) {
        let (rng, limit) = (self.rng.fork(), self.limit);
        let (reader, writer) = split(self.inner);
        let reader = Choppy {
            inner: reader,
            rng,
            limit,
        };
        let rng = self.rng;
        (
            reader,
            Choppy {
                inner: writer,
                rng,
                limit,
            },
        )
    }
}
impl<S: AsyncRead> AsyncRead for Choppy<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let (polls, size) = self.next(dst.len());
        pause(polls).await;
        self.inner.read(&mut dst[..size]).await
    }
}
impl<S: AsyncWrite> AsyncWrite for Choppy<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let (polls, size) = self.next(src.len());
        pause(polls).await;
        self.inner.write(&src[..size]).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.inner.flush().await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.inner.close_write().await
    }
}

impl Transport for Choppy<Socket> {
    type Reader = Choppy<SocketReader>;
    type Writer = Choppy<SocketWriter>;
    fn into_halves(self) -> (Self::Reader, Self::Writer) {
        self.divide(Socket::into_split)
    }
}

pub fn name() -> ServerName<'static> {
    ServerName::try_from("localhost").unwrap()
}

/// One authority for the whole process, because keys are slow to make.
pub fn tls() -> &'static (Connector, Acceptor) {
    static TLS: OnceLock<(Connector, Acceptor)> = OnceLock::new();
    TLS.get_or_init(|| {
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(DnType::CommonName, "ritsu-stress");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let authority = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(authority.der().clone()).unwrap();
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new(["localhost".to_owned()]).unwrap();
        let chain = vec![params.signed_by(&key, &authority).unwrap().der().clone()];
        let key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
        let client = ritsu_tls::client_config(roots).unwrap();
        let server = ritsu_tls::server_config(chain, key).unwrap();
        (
            Connector::new(Arc::new(client)),
            Acceptor::new(Arc::new(server)),
        )
    })
}
