//! Certificates, an in-memory pipe with scripted progress, and bounded runs.
#![allow(dead_code)]
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use ritsu::{
    io::{AsyncRead, AsyncWrite},
    LocalExecutor,
};
use rustls::{
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
    ClientConfig, RootCertStore, ServerConfig,
};
use std::{
    collections::VecDeque,
    future::{poll_fn, Future},
    io,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
    time::Duration,
};

/// Only a hang reaches this. The bound is generous for loaded machines.
pub fn run<T>(future: impl Future<Output = T>) -> T {
    let executor = LocalExecutor::new();
    executor
        .run_until(ritsu::io::timeout(Duration::from_secs(120), future))
        .expect("the test made no progress")
}

pub fn name(host: &str) -> ServerName<'static> {
    ServerName::try_from(host.to_owned()).unwrap()
}

pub struct Authority(CertifiedIssuer<'static, KeyPair>);

impl Authority {
    pub fn new() -> Self {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        Self(CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap())
    }

    pub fn pem(&self) -> String {
        self.0.pem()
    }

    pub fn roots(&self) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        roots.add(self.0.der().clone()).unwrap();
        roots
    }

    pub fn client(&self) -> ClientConfig {
        ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(self.roots())
            .with_no_client_auth()
    }

    pub fn server(&self, host: &str) -> ServerConfig {
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new([host.to_owned()]).unwrap();
        let certificate = params.signed_by(&key, &self.0).unwrap();
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
        ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], key)
            .unwrap()
    }
}

#[allow(deprecated)] // ring lacks post-quantum support, which is irrelevant here.
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    #[cfg(feature = "aws-lc-rs")]
    return Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    #[cfg(not(feature = "aws-lc-rs"))]
    return Arc::new(rustls::crypto::ring::default_provider());
}

/// How one end of the pipe makes progress.
#[derive(Clone, Copy)]
pub struct Script {
    /// Bytes moved by one call.
    pub chunk: usize,
    /// Suspend before every other read.
    pub hesitate: bool,
    /// Suspend in a write after bytes have already moved.
    pub unreported: bool,
}

pub const SMOOTH: Script = Script {
    chunk: usize::MAX,
    hesitate: false,
    unreported: false,
};
pub const HOSTILE: Script = Script {
    chunk: 1,
    hesitate: true,
    unreported: true,
};

#[derive(Default)]
struct Direction {
    bytes: VecDeque<u8>,
    capacity: usize,
    closed: bool,
    broken: bool,
    waiters: Vec<Waker>,
}

impl Direction {
    fn wake(&mut self) {
        self.waiters.drain(..).for_each(Waker::wake);
    }
    fn wait<T>(&mut self, cx: &Context<'_>) -> Poll<T> {
        self.waiters.push(cx.waker().clone());
        Poll::Pending
    }
}

pub struct Pipe {
    incoming: Arc<Mutex<Direction>>,
    outgoing: Arc<Mutex<Direction>>,
    script: Script,
    hesitated: bool,
}

/// Controls one direction from outside, like a failing network.
pub struct Tap(Arc<Mutex<Direction>>);

impl Tap {
    pub fn buffered(&self) -> usize {
        self.0.lock().unwrap().bytes.len()
    }
    /// End the stream after the buffered bytes.
    pub fn close(&self) {
        let mut direction = self.0.lock().unwrap();
        direction.closed = true;
        direction.wake();
    }
    /// Fail all later writes.
    pub fn sever(&self) {
        let mut direction = self.0.lock().unwrap();
        direction.broken = true;
        direction.wake();
    }
    pub fn corrupt(&self) {
        *self.0.lock().unwrap().bytes.back_mut().unwrap() ^= 1;
    }
    pub fn resize(&self, capacity: usize) {
        let mut direction = self.0.lock().unwrap();
        direction.capacity = capacity;
        direction.wake();
    }
}

pub fn pipe(capacity: usize, left: Script, right: Script) -> (Pipe, Pipe) {
    let direction = || {
        Arc::new(Mutex::new(Direction {
            capacity,
            ..Direction::default()
        }))
    };
    let (a, b) = (direction(), direction());
    let end = |incoming: &Arc<_>, outgoing: &Arc<_>, script| Pipe {
        incoming: Arc::clone(incoming),
        outgoing: Arc::clone(outgoing),
        script,
        hesitated: false,
    };
    (end(&a, &b, left), end(&b, &a, right))
}

impl Pipe {
    pub fn outgoing(&self) -> Tap {
        Tap(self.outgoing.clone())
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let mut outgoing = self.outgoing.lock().unwrap();
        outgoing.closed = true;
        outgoing.wake();
        drop(outgoing);
        let mut incoming = self.incoming.lock().unwrap();
        incoming.broken = true;
        incoming.wake();
    }
}

impl AsyncRead for Pipe {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        poll_fn(|cx| {
            if self.script.hesitate {
                self.hesitated = !self.hesitated;
                if self.hesitated {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
            }
            let mut incoming = self.incoming.lock().unwrap();
            if incoming.bytes.is_empty() {
                if incoming.closed {
                    return Poll::Ready(Ok(0));
                }
                return incoming.wait(cx);
            }
            let count = dst.len().min(self.script.chunk).min(incoming.bytes.len());
            for (slot, byte) in dst.iter_mut().zip(incoming.bytes.drain(..count)) {
                *slot = byte;
            }
            incoming.wake();
            Poll::Ready(Ok(count))
        })
        .await
    }
}

impl AsyncWrite for Pipe {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let count = poll_fn(|cx| {
            let mut outgoing = self.outgoing.lock().unwrap();
            if outgoing.broken {
                return Poll::Ready(Err(io::Error::from(io::ErrorKind::BrokenPipe)));
            }
            let room = outgoing.capacity.saturating_sub(outgoing.bytes.len());
            let count = src.len().min(self.script.chunk).min(room);
            if count == 0 {
                return outgoing.wait(cx);
            }
            outgoing.bytes.extend(&src[..count]);
            outgoing.wake();
            Poll::Ready(Ok(count))
        })
        .await?;
        if self.script.unreported {
            ritsu::coop::yield_now().await;
        }
        Ok(count)
    }
}

/// Bytes that reveal loss, duplication and reordering.
pub fn pattern(length: usize) -> Vec<u8> {
    (0..length as u32)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect()
}
