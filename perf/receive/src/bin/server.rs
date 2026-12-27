//! Sends as many bytes as the path asks for. The same Tokio program for every
//! client, so that only the client differs.
//!
//!     server PROTOCOL CERTIFICATE
//!
//! Prints its port. The certificate goes to the file, for the client to trust.
use bytes::Bytes;
use hyper::{
    body::{Body, Frame, Incoming, SizeHint},
    rt::{Read, Write},
    server::conn::{http1, http2},
    service::service_fn,
    Request, Response,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use receive::{Protocol, Result};
use std::{
    convert::Infallible,
    future::ready,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tokio::net::TcpListener;
use tokio_rustls::{rustls::pki_types::PrivatePkcs8KeyDer, TlsAcceptor};

const PIECE: usize = 64 * 1024;
static PATTERN: [u8; PIECE] = [0x5a; PIECE];

/// Bytes that are still to be sent. They come from static memory, so making them
/// costs nothing.
struct Pieces(u64);
impl Body for Pieces {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Bytes>, Infallible>>> {
        let count = self.0.min(PIECE as u64);
        self.0 -= count;
        let piece = Bytes::from_static(&PATTERN[..count as usize]);
        Poll::Ready((count > 0).then_some(Ok(Frame::data(piece))))
    }
    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.0)
    }
}

async fn serve(io: impl Read + Write + Unpin + Send + 'static, http2: bool) -> hyper::Result<()> {
    let service = service_fn(|request: Request<Incoming>| {
        let length = request.uri().path()[1..].parse().expect("a length");
        ready(Ok::<_, Infallible>(Response::new(Pieces(length))))
    });
    if http2 {
        http2::Builder::new(TokioExecutor::new())
            .serve_connection(io, service)
            .await
    } else {
        http1::Builder::new().serve_connection(io, service).await
    }
}

async fn run(protocol: Protocol, certificate: String) -> Result<()> {
    let own = rcgen::generate_simple_self_signed(["localhost".to_owned()])?;
    std::fs::write(certificate, own.cert.der())?;
    let key = PrivatePkcs8KeyDer::from(own.signing_key.serialize_der());
    let mut config = ritsu_tls::server_config(vec![own.cert.der().clone()], key.into())?;
    config.alpn_protocols = protocol.alpn();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    println!("{}", listener.local_addr()?.port());
    loop {
        let (stream, _) = listener.accept().await?;
        stream.set_nodelay(true)?;
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            // A client that leaves early is part of some measurements.
            let _ = if protocol.tls {
                let stream = acceptor.accept(stream).await.expect("a TLS client");
                serve(TokioIo::new(stream), protocol.http2).await
            } else {
                serve(TokioIo::new(stream), protocol.http2).await
            };
        });
    }
}

fn main() -> Result<()> {
    let mut arguments = std::env::args().skip(1);
    let protocol = Protocol::parse(&arguments.next().expect("a protocol"));
    let certificate = arguments.next().expect("a file for the certificate");
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(run(protocol, certificate))
}
