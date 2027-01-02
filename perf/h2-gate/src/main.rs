//! Stable-server adoption fixture. Only the public HTTP package is used here.
use bytes::{Buf, Bytes};
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Full, StreamBody};
use hyper::{
    body::{Frame, Incoming},
    client::conn::{http1, http2},
    rt::bounds::Http2ServerConnExec,
    service::service_fn,
    Request, Response, Version,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use ritsu::{
    io::{PollRead, PollWrite},
    sync::CancellationToken,
};
use ritsu_compat::{Compat, HyperExecutor};
use ritsu_http::{
    proto::{Headers, Status},
    requests::{serve_requests, Protocol, RequestExchange},
    Error, ServeConfig,
};
use std::{
    borrow::Cow,
    future::Future,
    io::Write,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use tokio_rustls::{
    rustls::{
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
        RootCertStore,
    },
    TlsAcceptor, TlsConnector,
};

mod peer;

const KIB: usize = 1024;
const MIB: usize = KIB * KIB;
const RECORD: usize = 4 * KIB;
const RECORDS: u8 = 4;
static DATA: [u8; 16 * KIB] = [0xa5; 16 * KIB];
type Fault = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Fault>;
type Body = UnsyncBoxBody<Bytes, Fault>;
type Reply = Pin<Box<dyn Future<Output = Result<Response<Body>>> + Send>>;

fn size(path: &str) -> Option<(usize, usize)> {
    match path {
        "/small" => Some((0, 64)),
        "/reply16k" => Some((0, 16 * KIB)),
        "/upload" => Some((MIB, 64)),
        "/bulk" => Some((0, 1024 * MIB)),
        _ => None,
    }
}

fn gate(label: &str) -> Result<()> {
    println!("{label}");
    std::io::stdout().flush()?;
    if std::io::stdin().read_line(&mut String::new())? == 0 {
        return Err("controller closed".into());
    }
    Ok(())
}

fn status_trailer() -> hyper::HeaderMap {
    let mut headers = hyper::HeaderMap::new();
    headers.insert("grpc-status", hyper::header::HeaderValue::from_static("0"));
    headers
}

fn parts(n: usize) -> impl Iterator<Item = Bytes> {
    (0..n)
        .step_by(DATA.len())
        .map(move |i| Bytes::from_static(&DATA[..(n - i).min(DATA.len())]))
}

fn body(n: usize) -> Body {
    if n <= DATA.len() {
        Full::new(Bytes::from_static(&DATA[..n]))
            .map_err(|never| match never {})
            .boxed_unsync()
    } else {
        StreamBody::new(futures_util::stream::iter(
            parts(n).map(|bytes| Ok(Frame::data(bytes))),
        ))
        .boxed_unsync()
    }
}

// Compare independent of transport chunking. Do not scan a constant fixture one
// byte at a time in one arm and use vectorized equality in the other.
fn consume(left: &mut usize, bytes: &[u8]) -> bool {
    if let Some(n) = left.checked_sub(bytes.len()) {
        if bytes.chunks(DATA.len()).all(|b| b == &DATA[..b.len()]) {
            *left = n;
            return true;
        }
    }
    false
}

#[inline(never)]
fn added_copy(bytes: &[u8]) {
    let mut scratch = [0; DATA.len()];
    scratch[..bytes.len()].copy_from_slice(bytes);
    std::hint::black_box(&scratch[..bytes.len()]);
}

async fn native<const RECORD_BYTES: usize, S: PollRead + PollWrite>(
    mut x: RequestExchange<S>,
    plant: bool,
    copy: bool,
) -> std::result::Result<(), Error> {
    let invalid = Error::InvalidState;
    if x.request().path() == "/duplex" {
        x.start(Status::OK, Headers::new(), None).await?;
        let mut record = [0; RECORD_BYTES];
        for idx in 0..RECORDS {
            let mut filled = 0;
            while filled < RECORD {
                let n = x.read(&mut record[filled..]).await?;
                if n == 0 || record[filled..filled + n].iter().any(|b| *b != idx) {
                    return Err(invalid("bad upload record"));
                }
                filled += n;
            }
            x.write(&record).await?;
        }
        if x.read(&mut [0]).await? != 0 {
            return Err(invalid("long duplex upload"));
        }
        return x
            .finish_with_trailers(&Headers::from_pairs([("grpc-status", "0")])?)
            .await;
    }
    let (mut input, output) = size(x.request().path()).ok_or_else(|| invalid("unknown path"))?;
    x.limit_body(input as u64);
    while input != 0 {
        let chunk = x.read_chunk().await?;
        if chunk.is_empty() || !consume(&mut input, &chunk) {
            return Err(invalid("bad upload"));
        }
        if copy {
            for piece in chunk.chunks(DATA.len()) {
                added_copy(piece);
            }
        }
    }
    if x.read(&mut [0]).await? != 0 {
        return Err(invalid("long upload"));
    }
    if plant {
        let end = Instant::now() + Duration::from_millis(1);
        while Instant::now() < end {
            std::hint::spin_loop();
        }
    }
    x.start(Status::OK, Headers::new(), Some(output as u64))
        .await?;
    for i in (0..output).step_by(DATA.len()) {
        x.write_owned(Cow::Borrowed(&DATA[..(output - i).min(DATA.len())]))
            .await?;
    }
    x.finish().await
}

// An exact reader shared by the hyper service and test peer. A read may end
// inside a frame; keep the suffix rather than assigning it to the wrong record.
struct Records(Incoming, Bytes);
impl Records {
    async fn read(&mut self, idx: u8) -> Result<()> {
        let mut left = RECORD;
        while left > 0 {
            if self.1.is_empty() {
                self.1 = self
                    .0
                    .frame()
                    .await
                    .ok_or("short record")??
                    .into_data()
                    .map_err(|_| "early trailer")?;
            }
            let n = left.min(self.1.len());
            if self.1[..n].iter().any(|b| *b != idx) {
                return Err("wrong record bytes".into());
            }
            self.1.advance(n);
            left -= n;
        }
        Ok(())
    }
    async fn finish(&mut self, trailer: bool) -> Result<()> {
        if !self.1.is_empty() {
            return Err("extra bytes in last record frame".into());
        }
        let mut seen = false;
        while let Some(frame) = self.0.frame().await {
            match frame?.into_trailers() {
                Ok(h) if trailer && !seen && h == status_trailer() => seen = true,
                Err(frame) if !seen && frame.data_ref().is_some_and(Bytes::is_empty) => (),
                _ => return Err("unexpected end of duplex stream".into()),
            }
        }
        if seen != trailer {
            return Err("missing status trailer".into());
        }
        Ok(())
    }
}

fn reply(req: Request<Incoming>) -> Reply {
    Box::pin(async move {
        let path = req.uri().path();
        if path == "/duplex" {
            let stream = futures_util::stream::try_unfold(
                (Records(req.into_body(), Bytes::new()), 0),
                |(mut records, idx)| async move {
                    let frame = match idx {
                        RECORDS => {
                            records.finish(false).await?;
                            Frame::trailers(status_trailer())
                        }
                        n if n < RECORDS => {
                            records.read(n).await?;
                            Frame::data(Bytes::from(vec![n; RECORD]))
                        }
                        _ => return Ok(None),
                    };
                    Ok(Some((frame, (records, idx + 1))))
                },
            );
            return Ok(Response::new(StreamBody::new(stream).boxed_unsync()));
        }
        let (mut input, output) = size(path).ok_or("unknown path")?;
        let mut upload = req.into_body();
        while let Some(frame) = upload.frame().await {
            if !consume(
                &mut input,
                &frame?.into_data().map_err(|_| "unexpected trailer")?,
            ) {
                return Err("bad upload".into());
            }
        }
        if input != 0 {
            return Err("short upload".into());
        }
        Ok(Response::builder()
            .header("content-length", output)
            .body(body(output))?)
    })
}

trait Socket: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static> Socket for T {}

async fn hyper_connection(
    io: impl Socket,
    tls: Option<TlsAcceptor>,
    exec: impl Http2ServerConnExec<Reply, Body>,
    stock: bool,
) -> Result<()> {
    let io: Box<dyn Socket> = if let Some(tls) = tls {
        let io = tls.accept(io).await?;
        if io.get_ref().1.alpn_protocol() != Some(b"h2") {
            return Err("bad server ALPN".into());
        }
        Box::new(io)
    } else {
        Box::new(io)
    };
    let mut builder = hyper::server::conn::http2::Builder::new(exec);
    if !stock {
        builder
            .initial_stream_window_size(65535)
            .initial_connection_window_size(MIB as u32)
            .max_concurrent_streams(100);
    }
    builder
        .serve_connection(TokioIo::new(io), service_fn(reply))
        .await?;
    Ok(())
}

fn runtime(n: usize) -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(n)
        .enable_all()
        .build()?)
}

fn server(arm: &str, cert: &str, workers: usize) -> Result<()> {
    let h1 = arm == "h1";
    let alpn = if h1 { b"http/1.1".as_slice() } else { b"h2" };
    let tls = if cert == "-" {
        None
    } else {
        let own = rcgen::generate_simple_self_signed(["localhost".to_owned()])?;
        std::fs::write(cert, own.cert.der())?;
        let key = PrivatePkcs8KeyDer::from(own.signing_key.serialize_der());
        let mut cfg = ritsu_tls::server_config(vec![own.cert.der().clone()], key.into())?;
        cfg.alpn_protocols = vec![alpn.to_vec()];
        Some(Arc::new(cfg))
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    println!("{}", listener.local_addr()?.port());
    match arm {
        "h1" | "h2" | "plant" => {
            let rt = ritsu::Runtime::new(workers, 16384)?;
            listener.set_nonblocking(true)?;
            let listener = ritsu::io::TcpListener::from_std(listener)?;
            let stop = CancellationToken::new();
            let plant = arm == "plant";
            let copy = std::env::var_os("H2_GATE_ADD_COPY").is_some();
            let config = ServeConfig::default();
            if let Some(tls) = tls {
                let accept = ritsu_tls::Acceptor::new(tls);
                rt.block_on(serve_requests(
                    listener,
                    rt.spawner(),
                    config,
                    stop,
                    move |socket| {
                        let accept = accept.clone();
                        async move {
                            socket.set_nodelay(true)?;
                            let io = accept.accept(socket).await?;
                            if io.alpn_protocol() != Some(alpn) {
                                return Err(std::io::Error::other("bad server ALPN"));
                            }
                            let protocol = Protocol::alpn(io.alpn_protocol())
                                .map_err(std::io::Error::other)?;
                            Ok((io, protocol))
                        }
                    },
                    move |x| native::<RECORD, _>(x, plant, copy),
                ))?;
            } else {
                rt.block_on(serve_requests(
                    listener,
                    rt.spawner(),
                    config,
                    stop,
                    move |socket| async move {
                        socket.set_nodelay(true)?;
                        Ok((socket, if h1 { Protocol::Http11 } else { Protocol::H2 }))
                    },
                    move |x| native::<RECORD, _>(x, plant, copy),
                ))?;
            }
            Err("native listener exited".into())
        }
        "tokio" | "stock" | "compat" => {
            let tls = tls.map(TlsAcceptor::from);
            let accept = || -> Result<_> {
                let (s, _) = listener.accept()?;
                s.set_nonblocking(true)?;
                s.set_nodelay(true)?;
                Ok((s, tls.clone()))
            };
            if arm == "compat" {
                let rt = ritsu::Runtime::new(workers, 16384)?;
                let sp = rt.spawner();
                let exec = HyperExecutor::new(sp.clone());
                loop {
                    let (io, tls) = accept()?;
                    let exec = exec.clone();
                    sp.spawn(async move {
                        hyper_connection(
                            Compat::new(ritsu::io::TcpStream::from_std(io)?),
                            tls,
                            exec,
                            false,
                        )
                        .await
                    })
                    .map_err(|_| "connection task refused")?
                    .detach();
                }
            }
            let stock = arm == "stock";
            let rt = runtime(workers)?;
            loop {
                let (io, tls) = accept()?;
                rt.spawn(async move {
                    hyper_connection(
                        tokio::net::TcpStream::from_std(io)?,
                        tls,
                        TokioExecutor::new(),
                        stock,
                    )
                    .await
                });
            }
        }
        _ => Err("unknown server arm".into()),
    }
}

fn future_sizes() {
    type Tls = ritsu_tls::TlsStream<ritsu::io::TcpStream>;
    fn bytes<F: Future>(_: impl FnOnce(RequestExchange<Tls>, bool, bool) -> F) -> usize {
        size_of::<F>()
    }
    println!("exchange_bytes={}", size_of::<RequestExchange<Tls>>());
    println!(
        "exchange_one_byte_read_bytes={}",
        bytes(|mut x, _, _| async move { x.read(&mut [0]).await })
    );
    println!("handler_bytes={}", bytes(native::<RECORD, Tls>));
    println!("handler_without_record_bytes={}", bytes(native::<0, Tls>));
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode] if mode == "future-sizes" => {
            future_sizes();
            Ok(())
        }
        [mode, arm, cert, workers] if mode == "server" => server(arm, cert, workers.parse()?),
        [mode, protocol, port, cert, shape, conns, slots, repeats, gap, workers] if mode == "client" => {
            let script = peer::Script::new(shape, conns.parse()?, slots.parse()?, repeats.parse()?, gap.parse()?)?;
            runtime(workers.parse()?)?.block_on(peer::run(protocol == "h1", port.parse()?, cert, script))
        }
        _ => Err("use server ARM CERT WORKERS or client PROTOCOL PORT CERT SHAPE CONNECTIONS SLOTS REPEATS GAP_US WORKERS".into()),
    }
}
