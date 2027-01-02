//! Network protocol replacement cells. The client is always Tokio and Hyper/tungstenite.
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Either, Full, StreamBody};
use hyper::{body::Incoming, service::service_fn, Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use receive::{Error, Result};
use ritsu::io::{AsyncRead, AsyncWrite, PollRead, PollWrite};
use ritsu_compat::{Compat, HyperExecutor};
use ritsu_http::{
    proto::Status,
    requests::{serve_requests, Protocol, RequestExchange},
    Monitor, ServeConfig, ServerConnection,
};
use std::{
    convert::Infallible,
    io::{self, IoSlice, Write},
    net::Ipv4Addr,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    task::{ready, Context, Poll},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead as TokioRead, AsyncReadExt, AsyncWrite as TokioWrite, ReadBuf},
    task::JoinHandle,
};
use tokio_rustls::{rustls, TlsAcceptor, TlsConnector};
use tokio_tungstenite::{
    tungstenite::{
        protocol::frame::{
            coding::{Data, OpCode},
            Frame,
        },
        Message,
    },
    WebSocketStream,
};

#[path = "protocells/census.rs"]
mod census;

const MIB: usize = 1 << 20;
const MAX_CONNECTIONS: u64 = 128;
const ARM: &str = match option_env!("PROTOCELLS_ARM") {
    Some(arm) => arm,
    None => "present",
};

#[derive(Clone, Copy)]
struct Cell {
    ws: bool,
    h2: bool,
    native: bool,
    tls: bool,
    streaming: bool,
    up: usize,
    down: usize,
}
impl Cell {
    fn parse(name: &str, up: &str, down: &str) -> Result<Self> {
        let (name, tls) = name
            .strip_suffix("-tls")
            .map_or((name, false), |s| (s, true));
        assert!(["h1", "h1-stream", "ws", "ws-stream", "h2", "h2-native"].contains(&name));
        let (up, down) = (up.parse()?, down.parse()?);
        assert!((up == 0 && name == "h1") || (8..=MIB).contains(&up));
        assert!((8..=MIB).contains(&down));
        Ok(Self {
            ws: name.starts_with("ws"),
            h2: name.starts_with("h2"),
            native: name == "h2-native",
            tls,
            streaming: name.ends_with("-stream"),
            up,
            down,
        })
    }
    fn alpn(self) -> Vec<Vec<u8>> {
        receive::Protocol {
            http2: self.h2,
            tls: self.tls,
        }
        .alpn()
    }
}

fn payload(id: u64, n: usize) -> Vec<u8> {
    let mut data = vec![id as u8 ^ 0x5a; n];
    data[..8].copy_from_slice(&id.to_be_bytes());
    data
}
fn piece(id: u64, offset: usize, data: &[u8]) -> bool {
    let prefix = id.to_be_bytes();
    let n = 8usize.saturating_sub(offset).min(data.len());
    (n == 0 || data[..n] == prefix[offset..offset + n])
        && data[n..].iter().all(|&b| b == (id as u8 ^ 0x5a))
}
fn bytes_id(data: &[u8], n: usize) -> Result<u64> {
    let id = u64::from_be_bytes(data.get(..8).ok_or("short message")?.try_into()?);
    if data.len() != n || !piece(id, 0, data) {
        return Err("incorrect WebSocket payload".into());
    }
    Ok(id)
}
async fn check(mut body: Incoming, id: u64, size: usize) -> Result<()> {
    let mut offset = 0;
    while let Some(frame) = body.frame().await {
        let data = frame?.into_data().map_err(|_| "unexpected trailers")?;
        if data.len() > size - offset || !piece(id, offset, &data) {
            return Err("incorrect HTTP body".into());
        }
        offset += data.len();
    }
    if offset != size {
        return Err("short HTTP body".into());
    }
    Ok(())
}

#[derive(Default)]
struct Counts {
    accepted: AtomicU64,
    finished: AtomicU64,
    replies: AtomicU64,
    errors: AtomicU64,
    ready: AtomicU64,
    refused: AtomicU64,
    timers: AtomicU64,
    charged: AtomicU64,
    deadlines: AtomicU64,
}
impl Counts {
    fn protocol_ready(&self) {
        if cfg!(feature = "census") {
            self.ready.fetch_add(1, Relaxed);
        }
    }
}
fn line(text: impl std::fmt::Display) {
    println!("{text}");
    std::io::stdout().flush().unwrap();
}
fn controls(
    counts: Arc<Counts>,
    monitor: Monitor,
    native: bool,
    tasks: impl Fn() -> usize + Send + 'static,
) {
    std::thread::spawn(move || {
        for command in std::io::stdin().lines() {
            match command.unwrap().as_str() {
                "census" => {
                    census::snapshot(&counts, tasks());
                    continue;
                }
                #[cfg(feature = "census")]
                "allocations" => {
                    census::allocations();
                    continue;
                }
                #[cfg(feature = "census")]
                "plant-census-leak" => {
                    std::hint::black_box(Box::leak(Box::new([0x5a_u8; 16 * 1024])));
                    continue;
                }
                #[cfg(feature = "census")]
                "plant-foreign-leak" => {
                    census::leak_foreign();
                    continue;
                }
                #[cfg(feature = "census")]
                "allocator-free" => {
                    line(census::allocator_free());
                    continue;
                }
                "stats" => {}
                _ => panic!("unknown controller command"),
            }
            let (accepted, finished, errors) = if native {
                let s = monitor.stats();
                (
                    s.total_connections,
                    s.total_connections - s.connections as u64,
                    s.failed + s.aborted + s.accept_errors,
                )
            } else {
                (
                    counts.accepted.load(Relaxed),
                    counts.finished.load(Relaxed),
                    0,
                )
            };
            line(format_args!(
                "{accepted},{finished},{},{}",
                counts.replies.load(Relaxed),
                errors + counts.errors.load(Relaxed)
            ));
        }
    });
}

async fn hyper_reply(
    req: Request<Incoming>,
    cell: Cell,
    counts: Arc<Counts>,
) -> Result<Response<Full<Bytes>>> {
    let id = req.uri().path().trim_start_matches('/').parse()?;
    check(req.into_body(), id, cell.up).await?;
    counts.replies.fetch_add(1, Relaxed);
    Ok(Response::new(Full::new(payload(id, cell.down).into())))
}
async fn reference(s: impl Socket, cell: Cell, counts: Arc<Counts>) -> Result<()> {
    if cell.ws {
        let mut ws = tokio_tungstenite::accept_async(s).await?;
        counts.protocol_ready();
        while let Some(message) = ws.next().await {
            match message? {
                Message::Binary(data) => {
                    let id = bytes_id(&data, cell.up)?;
                    ws.send(Message::Binary(payload(id, cell.down).into()))
                        .await?;
                    counts.replies.fetch_add(1, Relaxed);
                }
                Message::Close(_) => {
                    ws.flush().await?;
                    return Ok(());
                }
                _ => return Err("unexpected WebSocket message".into()),
            }
        }
        return Err("missing WebSocket close".into());
    }
    counts.protocol_ready();
    let service = service_fn(move |req| hyper_reply(req, cell, counts.clone()));
    if cell.h2 {
        hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .initial_stream_window_size(65535)
            .initial_connection_window_size(MIB as u32)
            .serve_connection(TokioIo::new(s), service)
            .await?;
    } else if std::env::var_os("UPLOAD_FIXED_HYPER").is_some() {
        hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(ReadCap(s)), service)
            .await?;
    } else {
        hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(s), service)
            .await?;
    }
    Ok(())
}
async fn ritsu_peer(
    s: impl AsyncRead + AsyncWrite + PollRead + PollWrite + Unpin + 'static,
    cell: Cell,
    counts: Arc<Counts>,
    exec: HyperExecutor,
) -> Result<()> {
    if cell.h2 {
        counts.protocol_ready();
        hyper::server::conn::http2::Builder::new(exec)
            .initial_stream_window_size(65535)
            .initial_connection_window_size(MIB as u32)
            .serve_connection(
                TokioIo::new(Compat::new(s)),
                service_fn(move |req| hyper_reply(req, cell, counts.clone())),
            )
            .await?;
    } else if cell.ws {
        let mut ws = ritsu_ws::accept(s, &Default::default(), Default::default()).await?;
        counts.protocol_ready();
        while let Some(message) = ws.recv().await? {
            let ritsu_ws::Message::Binary(data) = message else {
                return Err("expected binary message".into());
            };
            let id = bytes_id(&data, cell.up)?;
            ws.send(ritsu_ws::Payload::Binary(&payload(id, cell.down)))
                .await?;
            counts.replies.fetch_add(1, Relaxed);
        }
    } else {
        counts.protocol_ready();
        ServerConnection::new(s, Default::default())
            .run(&|mut x| {
                let counts = counts.clone();
                async move {
                    let bad = ritsu_http::Error::InvalidState("incorrect request body or identity");
                    let id = x
                        .request()
                        .target
                        .trim_start_matches('/')
                        .parse()
                        .map_err(|_| bad)?;
                    let data = x.read_to_end(cell.up).await?;
                    if data.len() != cell.up || !piece(id, 0, &data) {
                        return Err(ritsu_http::Error::InvalidState("incorrect request body"));
                    }
                    x.respond(ritsu_http::Response::new(Status::OK).body(payload(id, cell.down)))
                        .await?;
                    counts.replies.fetch_add(1, Relaxed);
                    Ok(())
                }
            })
            .await?;
    }
    Ok(())
}
async fn native_reply<S: ritsu::io::PollRead + ritsu::io::PollWrite>(
    mut x: RequestExchange<S>,
    cell: Cell,
    counts: Arc<Counts>,
) -> std::result::Result<(), ritsu_http::Error> {
    let id = x
        .request()
        .path()
        .trim_start_matches('/')
        .parse()
        .map_err(|_| ritsu_http::Error::InvalidState("incorrect request identity"))?;
    let data = x.read_to_end(cell.up).await?;
    if data.len() != cell.up || !piece(id, 0, &data) {
        counts.errors.fetch_add(1, Relaxed);
        return Err(ritsu_http::Error::InvalidState("incorrect request body"));
    }
    x.respond(ritsu_http::Response::new(Status::OK).body(payload(id, cell.down)))
        .await?;
    counts.replies.fetch_add(1, Relaxed);
    Ok(())
}
fn tokio_runtime(workers: usize) -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()?)
}
fn server(cell: Cell, certificate: &str, workers: usize, limit: u64, overload: bool) -> Result<()> {
    assert!(!overload || (!cell.tls && !cell.h2 && !cell.ws));
    let config = if cell.tls {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
        let cert =
            rcgen::CertificateParams::new(vec!["localhost".to_owned()])?.self_signed(&key)?;
        std::fs::write(certificate, cert.der())?;
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
        let mut cfg = ritsu_tls::server_config(vec![cert.der().clone()], key.into())?;
        cfg.alpn_protocols = cell.alpn();
        cfg.send_tls13_tickets = 0;
        cfg.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        Some(Arc::new(cfg))
    } else {
        None
    };
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let counts = Arc::<Counts>::default();
    let monitor = Monitor::new();
    let accept = || -> Result<_> {
        loop {
            let (s, _) = listener.accept()?;
            if counts.accepted.load(Relaxed) - counts.finished.load(Relaxed) >= limit {
                if !overload {
                    return Err("benchmark connection limit exceeded".into());
                }
                drop(s);
                counts.refused.fetch_add(1, Relaxed);
                continue;
            }
            s.set_nonblocking(true)?;
            s.set_nodelay(true)?;
            counts.accepted.fetch_add(1, Relaxed);
            return Ok((s, config.clone(), counts.clone()));
        }
    };
    if ARM == "tokio" {
        assert!(!cell.native);
        let rt = tokio_runtime(workers)?;
        let metrics = rt.metrics();
        controls(counts.clone(), monitor, false, move || {
            metrics.num_alive_tasks()
        });
        line(port);
        loop {
            let (s, cfg, counts) = accept()?;
            if overload {
                rt.spawn(census::serve_overload(
                    move || tokio::net::TcpStream::from_std(s),
                    cell,
                    counts,
                    tokio::time::sleep,
                ));
                continue;
            }
            rt.spawn(async move {
                let result = async {
                    let s = tokio::net::TcpStream::from_std(s)?;
                    if let Some(cfg) = cfg {
                        let io = TlsAcceptor::from(cfg).accept(s).await?;
                        reference(io, cell, counts.clone()).await
                    } else {
                        reference(s, cell, counts.clone()).await
                    }
                }
                .await;
                finished(&counts, result);
            });
        }
    }
    let rt = ritsu::Runtime::new(workers, 16384)?;
    let sp = rt.spawner();
    let meter = sp.clone();
    controls(counts.clone(), monitor.clone(), cell.native, move || {
        meter.outstanding_tasks()
    });
    if cell.native {
        listener.set_nonblocking(true)?;
        let listener = ritsu::io::TcpListener::from_std(listener)?;
        let mut config_serve = ServeConfig::default();
        config_serve.monitor = monitor;
        config_serve.max_connections = MAX_CONNECTIONS as usize;
        let stop = ritsu::sync::CancellationToken::new();
        line(port);
        if let Some(cfg) = config {
            rt.block_on(serve_requests(
                listener,
                sp,
                config_serve,
                stop,
                move |s| {
                    let acceptor = ritsu_tls::Acceptor::new(cfg.clone());
                    async move {
                        s.set_nodelay(true)?;
                        Ok((acceptor.accept(s).await?, Protocol::H2))
                    }
                },
                move |x| native_reply(x, cell, counts.clone()),
            ))?;
        } else {
            rt.block_on(serve_requests(
                listener,
                sp,
                config_serve,
                stop,
                |s| async move {
                    s.set_nodelay(true)?;
                    Ok((s, Protocol::H2))
                },
                move |x| native_reply(x, cell, counts.clone()),
            ))?;
        }
        return Err("native server stopped".into());
    }
    let exec = HyperExecutor::new(sp.clone());
    line(port);
    loop {
        let (s, cfg, counts) = accept()?;
        if overload {
            sp.spawn(census::serve_overload(
                move || ritsu::io::TcpStream::from_std(s).map(Compat::new),
                cell,
                counts,
                ritsu::time::sleep,
            ))
            .map_err(|_| "server admission rejected")?
            .detach();
            continue;
        }
        let exec = exec.clone();
        sp.spawn(async move {
            let result = async {
                let s = ritsu::io::TcpStream::from_std(s)?;
                if let Some(cfg) = cfg {
                    let io = ritsu_tls::Acceptor::new(cfg).accept(s).await?;
                    ritsu_peer(io, cell, counts.clone(), exec).await
                } else {
                    ritsu_peer(s, cell, counts.clone(), exec).await
                }
            }
            .await;
            finished(&counts, result);
        })
        .map_err(|_| "server admission rejected")?
        .detach();
    }
}
fn finished(counts: &Counts, result: Result<()>) {
    if let Err(error) = result {
        eprintln!("{ARM} server: {error:?}");
        counts.errors.fetch_add(1, Relaxed);
    }
    counts.finished.fetch_add(1, Relaxed);
}

trait Socket: TokioRead + TokioWrite + Unpin + Send + 'static {}
impl<T: TokioRead + TokioWrite + Unpin + Send + 'static> Socket for T {}

// Hyper's max_buf_size limits reservation, not the exact offered slice.
struct ReadCap<S>(S);

impl<S: TokioRead + Unpin> TokioRead for ReadCap<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut (&mut self.0).take(8192)).poll_read(cx, dst)
    }
}

impl<S: TokioWrite + Unpin> TokioWrite for ReadCap<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, src)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        parts: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write_vectored(cx, parts)
    }
    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

struct Settings {
    header: [u8; 9],
    read: usize,
    seen: tokio::sync::oneshot::Sender<()>,
}
struct DrainH2(Box<dyn Socket>, bool, Option<Settings>);
impl TokioRead for DrainH2 {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let offset = dst.filled().len();
        ready!(Pin::new(&mut self.0).poll_read(cx, dst))?;
        if let Some(settings) = &mut self.2 {
            let data = &dst.filled()[offset..];
            let n = data.len().min(9 - settings.read);
            settings.header[settings.read..settings.read + n].copy_from_slice(&data[..n]);
            settings.read += n;
            if settings.read == 9 {
                let settings = self.2.take().unwrap();
                if settings.header[3..] != [4, 0, 0, 0, 0, 0] {
                    return Poll::Ready(Err(io::ErrorKind::InvalidData.into()));
                }
                let _ = settings.seen.send(());
            }
        }
        Poll::Ready(Ok(()))
    }
}
impl TokioWrite for DrainH2 {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, src)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write_vectored(cx, src)
    }
    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if !self.1 {
            ready!(Pin::new(&mut self.0).poll_shutdown(cx))?;
            self.1 = true;
        }
        // All bodies are checked before shutdown. Keep reading the peer's last
        // control frames so dropping the socket cannot reset an unread flight.
        let mut buf = [0; 4096];
        loop {
            let mut dst = ReadBuf::new(&mut buf);
            ready!(Pin::new(&mut self.0).poll_read(cx, &mut dst))?;
            if dst.filled().is_empty() {
                return Poll::Ready(Ok(()));
            }
        }
    }
}

type Piece = std::result::Result<hyper::body::Frame<Bytes>, Infallible>;
type Body = Either<Full<Bytes>, StreamBody<futures_util::stream::Iter<std::vec::IntoIter<Piece>>>>;
enum Peer {
    Http1(
        hyper::client::conn::http1::SendRequest<Body>,
        JoinHandle<hyper::Result<()>>,
    ),
    Http2(
        hyper::client::conn::http2::SendRequest<Body>,
        JoinHandle<hyper::Result<()>>,
    ),
    Ws(Box<WebSocketStream<Box<dyn Socket>>>),
}
impl Peer {
    async fn open(cell: Cell, port: u16, tls: Option<&TlsConnector>) -> Result<Self> {
        Self::connect(cell, port, tls, false).await
    }
    async fn connect(
        cell: Cell,
        port: u16,
        tls: Option<&TlsConnector>,
        wait_h2: bool,
    ) -> Result<Self> {
        let socket = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        socket.set_nodelay(true)?;
        let io: Box<dyn Socket> = if let Some(tls) = tls {
            let stream = tls.connect("localhost".try_into()?, socket).await?;
            if stream.get_ref().1.alpn_protocol() != Some(cell.alpn()[0].as_slice()) {
                return Err("unexpected ALPN".into());
            }
            Box::new(stream)
        } else {
            Box::new(socket)
        };
        if cell.ws {
            let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", io).await?;
            Ok(Self::Ws(Box::new(ws)))
        } else if cell.h2 {
            let (settings, observed) = if wait_h2 {
                let (seen, observed) = tokio::sync::oneshot::channel();
                (
                    Some(Settings {
                        header: [0; 9],
                        read: 0,
                        seen,
                    }),
                    Some(observed),
                )
            } else {
                (None, None)
            };
            let (tx, conn) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
                .initial_stream_window_size(MIB as u32)
                .initial_connection_window_size((8 * MIB) as u32)
                .handshake(TokioIo::new(DrainH2(io, false, settings)))
                .await?;
            let job = tokio::spawn(conn);
            if let Some(observed) = observed {
                observed.await?;
            }
            Ok(Self::Http2(tx, job))
        } else {
            let (tx, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
            Ok(Self::Http1(tx, tokio::spawn(conn)))
        }
    }
    async fn exchange(&mut self, cell: Cell, id: u64, fresh: bool) -> Result<()> {
        if let Self::Ws(ws) = self {
            let data = Bytes::from(payload(id, cell.up));
            if cell.streaming {
                for i in (0..data.len()).step_by(16 * 1024) {
                    let end = (i + 16 * 1024).min(data.len());
                    let opcode = OpCode::Data(if i == 0 { Data::Binary } else { Data::Continue });
                    ws.feed(Message::Frame(Frame::message(
                        data.slice(i..end),
                        opcode,
                        end == data.len(),
                    )))
                    .await?;
                }
                ws.flush().await?;
            } else {
                ws.send(Message::Binary(data)).await?;
            }
            let Some(Ok(Message::Binary(data))) = ws.next().await else {
                return Err("missing binary reply".into());
            };
            if bytes_id(&data, cell.down)? != id {
                return Err("wrong reply identity".into());
            }
            return Ok(());
        }
        let uri = if cell.h2 {
            format!(
                "{}://localhost/{id}",
                if cell.tls { "https" } else { "http" }
            )
        } else {
            format!("/{id}")
        };
        let method = if cell.up == 0 { "GET" } else { "POST" };
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "localhost");
        if fresh && !cell.h2 {
            req = req.header("connection", "close");
        }
        let data = if cell.up == 0 {
            Bytes::new()
        } else {
            Bytes::from(payload(id, cell.up))
        };
        let body = if cell.streaming {
            let chunks = (0..data.len())
                .step_by(16 * 1024)
                .map(|i| {
                    Ok(hyper::body::Frame::data(
                        data.slice(i..(i + 16 * 1024).min(data.len())),
                    ))
                })
                .collect::<Vec<_>>();
            Either::Right(StreamBody::new(futures_util::stream::iter(chunks)))
        } else {
            Either::Left(Full::new(data))
        };
        let req = req.body(body)?;
        let reply = match self {
            Self::Http1(tx, _) => {
                tx.ready().await?;
                tx.send_request(req).await?
            }
            Self::Http2(tx, _) => {
                tx.ready().await?;
                tx.send_request(req).await?
            }
            Self::Ws(_) => unreachable!(),
        };
        if reply.status() != 200 {
            return Err(format!("unexpected status: {}", reply.status()).into());
        }
        check(reply.into_body(), id, cell.down).await
    }
    async fn close(self) -> Result<()> {
        match self {
            Self::Http1(tx, job) => {
                drop(tx);
                job.await??;
            }
            Self::Http2(tx, job) => {
                drop(tx);
                job.await??;
            }
            Self::Ws(mut ws) => {
                WebSocketStream::close(&mut ws, None).await?;
                if !matches!(ws.next().await, Some(Ok(Message::Close(_)))) {
                    return Err("missing close reply".into());
                }
            }
        }
        Ok(())
    }
}
fn barrier(label: impl std::fmt::Display) -> Result<()> {
    line(label);
    let mut command = String::new();
    std::io::stdin().read_line(&mut command)?;
    if command.trim_end() != "go" {
        return Err("controller closed".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Load {
    lanes: usize,
    requests: usize,
    rate: u64,
    fresh: bool,
    smoke: bool,
}
fn connector(cell: Cell, certificate: &str) -> Result<Option<TlsConnector>> {
    Ok(if cell.tls {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(std::fs::read(certificate)?.into())?;
        let mut cfg = ritsu_tls::client_config(roots)?;
        cfg.resumption = rustls::client::Resumption::disabled();
        cfg.alpn_protocols = cell.alpn();
        Some(TlsConnector::from(Arc::new(cfg)))
    } else {
        None
    })
}
async fn client(cell: Cell, port: u16, certificate: &str, load: Load) -> Result<()> {
    let tls = connector(cell, certificate)?;
    let mut peers = Vec::new();
    for lane in 0..load.lanes {
        let mut peer = Peer::open(cell, port, tls.as_ref()).await?;
        peer.exchange(cell, u64::MAX - lane as u64, load.fresh)
            .await?;
        if load.fresh {
            peer.close().await?;
            peers.push(None);
        } else {
            peers.push(Some(peer));
        }
    }
    // Keep the sleeping pacer alive across both CPU snapshots so its CPU is counted.
    let (control, pace) = std::sync::mpsc::channel();
    let pacer = (load.rate > 0).then(|| {
        std::thread::spawn(move || -> Result<()> {
            let (start, queues): (Instant, Vec<tokio::sync::mpsc::Sender<Instant>>) =
                pace.recv()?;
            for i in 0..load.requests {
                let due = start + Duration::from_nanos(i as u64 * 1_000_000_000 / load.rate);
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                queues[i % load.lanes].try_send(due)?;
            }
            let _ = pace.recv();
            Ok(())
        })
    });
    barrier("ready")?;
    let start = Instant::now();
    let mut jobs = tokio::task::JoinSet::new();
    let mut queues = Vec::new();
    for (lane, mut peer) in peers.into_iter().enumerate() {
        let (tx, mut queue) = tokio::sync::mpsc::channel(load.requests.div_ceil(load.lanes));
        queues.push(tx);
        let tls = tls.clone();
        jobs.spawn(async move {
            let mut samples = Vec::new();
            for id in (lane..load.requests).step_by(load.lanes) {
                let due = if load.rate == 0 {
                    Instant::now()
                } else {
                    queue.recv().await.ok_or("pacer ended early")?
                };
                let launch = Instant::now();
                if load.fresh {
                    peer = Some(Peer::open(cell, port, tls.as_ref()).await?);
                }
                peer.as_mut()
                    .unwrap()
                    .exchange(cell, id as u64, load.fresh)
                    .await?;
                samples.push(if load.smoke {
                    (0, 0)
                } else {
                    (
                        due.elapsed().as_nanos(),
                        launch.saturating_duration_since(due).as_nanos(),
                    )
                });
                if load.fresh {
                    peer.take().unwrap().close().await?;
                }
            }
            Ok::<_, Error>((samples, peer))
        });
    }
    if pacer.is_some() {
        control.send((start, queues))?;
    }
    let mut samples = Vec::with_capacity(load.requests);
    let mut peers = Vec::new();
    while let Some(job) = jobs.join_next().await {
        let (mut sample, peer) = job??;
        samples.append(&mut sample);
        peers.extend(peer);
    }
    let elapsed = (!load.smoke).then(|| start.elapsed().as_nanos());
    barrier("done")?;
    drop(control);
    if let Some(pacer) = pacer {
        pacer.join().map_err(|_| "pacer panicked")??;
    }
    for peer in peers {
        peer.close().await?;
    }
    assert_eq!(samples.len(), load.requests);
    if let Some(elapsed) = elapsed {
        let n = samples.len();
        let mut latency: Vec<_> = samples.iter().map(|s| s.0).collect();
        let mut lag: Vec<_> = samples.iter().map(|s| s.1).collect();
        let p99 = *latency.select_nth_unstable((n * 99).div_ceil(100) - 1).1;
        let p999 = *latency.select_nth_unstable((n * 999).div_ceil(1000) - 1).1;
        let lag99 = lag.select_nth_unstable((n * 99).div_ceil(100) - 1).1;
        line(format_args!("{n},{elapsed},{p99},{p999},{lag99}"));
    } else {
        line(samples.len());
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode, name, up, down, cert, workers] if mode == "server" => server(
            Cell::parse(name, up, down)?,
            cert,
            workers.parse()?,
            MAX_CONNECTIONS,
            false,
        ),
        [mode, name, up, down, cert, workers, limit] if mode == "server" => server(
            Cell::parse(name, up, down)?,
            cert,
            workers.parse()?,
            limit.parse()?,
            false,
        ),
        [mode, name, up, down, cert, port, lanes, requests, rate, fresh, smoke]
            if mode == "client" =>
        {
            let load = Load {
                lanes: lanes.parse()?,
                requests: requests.parse()?,
                rate: rate.parse()?,
                fresh: fresh.parse()?,
                smoke: smoke.parse()?,
            };
            assert!(load.lanes > 0 && load.requests >= load.lanes);
            tokio_runtime(1)?.block_on(client(
                Cell::parse(name, up, down)?,
                port.parse()?,
                cert,
                load,
            ))
        }
        [mode, name, cert, workers, limit, kind] if mode == "census-server" => server(
            Cell::parse(name, "64", "64")?,
            cert,
            workers.parse()?,
            limit.parse()?,
            kind == "overload",
        ),
        [mode, name, cert, port, n, kind, cycles] if mode == "census-client" => {
            let cell = Cell::parse(name, "64", "64")?;
            tokio_runtime(1)?.block_on(census::client(
                cell,
                cert,
                port.parse()?,
                n.parse()?,
                kind,
                cycles.parse()?,
            ))
        }
        [mode] if mode == "arm" => {
            line(ARM);
            Ok(())
        }
        _ => Err("invalid protocells command".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_control_caps_the_socket_read_not_the_backing_buffer() {
        let input = [7; 16 * 1024];
        let mut output = [0; 16 * 1024];
        let mut buf = ReadBuf::new(&mut output);
        let mut reader = ReadCap(&input[..]);
        let mut cx = Context::from_waker(std::task::Waker::noop());
        assert!(matches!(
            Pin::new(&mut reader).poll_read(&mut cx, &mut buf),
            Poll::Ready(Ok(()))
        ));
        assert_eq!(buf.filled(), &input[..8192]);
        assert_eq!(reader.0, &input[8192..]);
    }

    #[test]
    fn payload_checks_full_identity_and_fragmented_bytes() {
        let mut data = payload(1025, 64);
        assert!(piece(1025, 0, &data[..3]));
        assert!(piece(1025, 3, &data[3..]));
        assert!(!piece(769, 0, &data));
        data[63] ^= 1;
        assert!(bytes_id(&data, 64).is_err());
        assert!(bytes_id(&data[..63], 64).is_err());
    }
}
