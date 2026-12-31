//! Certificates, an in-memory pipe with scripted progress, and bounded runs.
#![allow(dead_code)]
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};
use ritsu::{
    future::try_join,
    io::{AsyncRead, AsyncWrite, PollRead, PollState, TcpListener, TcpStream},
    LocalExecutor,
};
use ritsu_tls::{rustls, Transport};
use rustls::{
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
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
    // Present core only: scripts/duplex.sh exercises both ways of waiting for sockets.
    let executor = match std::env::var("RITSU_TEST_IO_DRIVER").as_deref() {
        Ok("worker") => LocalExecutor::with_io_driver(ritsu::io::IoDriver::Worker),
        _ => LocalExecutor::new(),
    };
    executor
        .run_until(ritsu::time::timeout(Duration::from_secs(120), future))
        .expect("the test made no progress")
}

pub fn name(host: &str) -> ServerName<'static> {
    ServerName::try_from(host.to_owned()).unwrap()
}

pub struct Authority(CertifiedIssuer<'static, KeyPair>);

impl Authority {
    pub fn new() -> Self {
        let mut params = CertificateParams::default();
        // OpenSSL takes a certificate with equal issuer and subject for
        // self-signed, so do not keep the default name everywhere.
        params
            .distinguished_name
            .push(DnType::CommonName, "Ritsu test authority");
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
        ritsu_tls::client_config(self.roots()).unwrap()
    }

    pub fn identity(&self, host: &str) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new([host.to_owned()]).unwrap();
        let certificate = params.signed_by(&key, &self.0).unwrap();
        let key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
        (vec![certificate.der().clone()], key)
    }

    pub fn server(&self, host: &str) -> ServerConfig {
        let (chain, key) = self.identity(host);
        ritsu_tls::server_config(chain, key).unwrap()
    }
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
    flushes: usize,
    reads: usize,
    interruptions: usize,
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

pub struct PipeReader {
    incoming: Arc<Mutex<Direction>>,
    outgoing: Arc<Mutex<Direction>>,
    script: Script,
    hesitated: bool,
}

pub struct PipeWriter {
    outgoing: Arc<Mutex<Direction>>,
    script: Script,
}

pub struct Pipe {
    reader: PipeReader,
    writer: PipeWriter,
}

/// Controls one direction from outside, like a failing network.
pub struct Tap(Arc<Mutex<Direction>>);

impl Tap {
    pub fn buffered(&self) -> usize {
        self.0.lock().unwrap().bytes.len()
    }
    pub fn reads(&self) -> usize {
        self.0.lock().unwrap().reads
    }
    pub fn flushes(&self) -> usize {
        self.0.lock().unwrap().flushes
    }
    pub fn is_closed(&self) -> bool {
        self.0.lock().unwrap().closed
    }
    /// Interrupt the next reads, even if nothing has arrived.
    pub fn interrupt(&self, reads: usize) {
        self.0.lock().unwrap().interruptions = reads;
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
        reader: PipeReader {
            incoming: Arc::clone(incoming),
            outgoing: Arc::clone(outgoing),
            script,
            hesitated: false,
        },
        writer: PipeWriter {
            outgoing: Arc::clone(outgoing),
            script,
        },
    };
    (end(&a, &b, left), end(&b, &a, right))
}

impl Pipe {
    pub fn outgoing(&self) -> Tap {
        self.reader.outgoing()
    }
}

impl PipeReader {
    pub fn outgoing(&self) -> Tap {
        Tap(self.outgoing.clone())
    }
}

impl Transport for Pipe {
    type Reader = PipeReader;
    type Writer = PipeWriter;

    fn into_halves(self) -> (PipeReader, PipeWriter) {
        (self.reader, self.writer)
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        let mut outgoing = self.outgoing.lock().unwrap();
        outgoing.closed = true;
        outgoing.wake();
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        let mut incoming = self.incoming.lock().unwrap();
        incoming.broken = true;
        incoming.wake();
    }
}

impl AsyncRead for Pipe {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.reader.read(dst).await
    }
}

impl AsyncWrite for Pipe {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.writer.write(src).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.writer.flush().await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.writer.close_write().await
    }
}

impl AsyncRead for PipeReader {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let mut state = PollState::new();
        poll_fn(|cx| self.poll_read(&mut state, cx, dst)).await
    }
}

impl PollRead for PipeReader {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if self.script.hesitate {
            self.hesitated = !self.hesitated;
            if self.hesitated {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
        }
        let mut incoming = self.incoming.lock().unwrap();
        if incoming.interruptions > 0 {
            incoming.interruptions -= 1;
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        }
        if incoming.bytes.is_empty() {
            if incoming.closed {
                return Poll::Ready(Ok(0));
            }
            return incoming.wait(cx);
        }
        incoming.reads += 1;
        let count = dst.len().min(self.script.chunk).min(incoming.bytes.len());
        for (slot, byte) in dst.iter_mut().zip(incoming.bytes.drain(..count)) {
            *slot = byte;
        }
        incoming.wake();
        Poll::Ready(Ok(count))
    }
}

impl AsyncWrite for PipeWriter {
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
    async fn flush(&mut self) -> io::Result<()> {
        ritsu::coop::yield_now().await;
        self.outgoing.lock().unwrap().flushes += 1;
        Ok(())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        ritsu::coop::yield_now().await;
        let mut outgoing = self.outgoing.lock().unwrap();
        outgoing.closed = true;
        outgoing.wake();
        Ok(())
    }
}

/// Both ends of a connection over loopback.
pub async fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let (a, b) = try_join(TcpStream::connect(address), listener.accept())
        .await
        .unwrap();
    (a, b.0)
}

/// Bytes that reveal loss, duplication and reordering.
pub fn pattern(length: usize) -> Vec<u8> {
    (0..length as u32)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect()
}
