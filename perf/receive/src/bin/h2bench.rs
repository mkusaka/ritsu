//! HTTP/2 server pilot and independent replay client. See docs/http2-measure.md.
#[path = "h2bench/cost.rs"]
mod cost;
#[path = "h2bench/wire.rs"]
mod wire;

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::{
    body::{Body, Frame, Incoming, SizeHint},
    client::conn::http2::{Builder, SendRequest},
    rt::bounds::Http2ServerConnExec,
    service::service_fn,
    Request, Response,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use receive::Result;
use ritsu_compat::{Compat, HyperExecutor};
use ritsu_http::{
    proto::{Headers, Status},
    requests::{serve_requests, Protocol, RequestExchange},
    ServeConfig,
};
use std::{
    convert::Infallible,
    future::Future,
    io::Write,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::{
    rustls::{
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
        RootCertStore,
    },
    TlsAcceptor, TlsConnector,
};

const MIB: usize = 1 << 20;
const GIB: usize = 1024 * MIB;
static CHUNK: [u8; 65536] = [90; 65536];
struct Payload(usize);
impl Body for Payload {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Bytes>, Infallible>>> {
        let n = self.0.min(CHUNK.len());
        self.0 -= n;
        Poll::Ready((n != 0).then(|| Ok(Frame::data(Bytes::from_static(&CHUNK[..n])))))
    }
    fn is_end_stream(&self) -> bool {
        self.0 == 0
    }
    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.0 as u64)
    }
}
async fn check(mut body: Incoming, expected: usize) -> Result<()> {
    let mut left = expected;
    while let Some(frame) = body.frame().await {
        let frame = frame?;
        let data = frame.data_ref().ok_or("unexpected trailers")?;
        left = left.checked_sub(data.len()).ok_or("long body")?;
    }
    if left != 0 {
        return Err("short body".into());
    }
    Ok(())
}
fn sizes(path: &str) -> Option<(usize, usize)> {
    match path {
        "/cost/get1" | "/cost/get30" | "/cost/burst100" => Some((0, 0)),
        "/cost/reply1k" => Some((0, 1024)),
        "/cost/post16k" => Some((16384, 0)),
        "/upload" => Some((MIB, 64)),
        "/download" => Some((0, GIB)),
        "/download1m" => Some((0, MIB)),
        "/small" => Some((0, 64)),
        "/reply125" => Some((0, 125)),
        _ => None,
    }
}
async fn native_reply<S: ritsu::io::PollRead + ritsu::io::PollWrite>(
    mut x: RequestExchange<S>,
) -> std::result::Result<(), ritsu_http::Error> {
    let path = x.request().path();
    let (mut input, mut output) =
        sizes(path).ok_or(ritsu_http::Error::InvalidState("bad script"))?;
    let cost = path.starts_with("/cost/");
    let upload = input != 0;
    x.limit_body(input as u64);
    while input > 0 {
        let chunk = x.read_chunk().await?;
        if cost && chunk.as_slice() != &CHUNK[..chunk.len()] {
            return Err(ritsu_http::Error::InvalidState("wrong upload"));
        }
        let n = chunk.len();
        if n == 0 {
            return Err(ritsu_http::Error::InvalidState("short body"));
        }
        input = input
            .checked_sub(n)
            .ok_or(ritsu_http::Error::InvalidState("long body"))?;
    }
    if cost {
        if upload && x.read(&mut [0; 1]).await? != 0 {
            return Err(ritsu_http::Error::InvalidState("long body"));
        }
        if output == 0 {
            return x.respond(ritsu_http::Response::new(Status::OK)).await;
        }
    } else {
        x.read(&mut [0]).await?;
    }
    x.start(Status::OK, Headers::new(), Some(output as u64))
        .await?;
    while output > 0 {
        let n = output.min(CHUNK.len());
        x.write_owned(std::borrow::Cow::Borrowed(&CHUNK[..n]))
            .await?;
        output -= n;
    }
    x.finish().await
}
type Reply = Pin<Box<dyn Future<Output = Result<Response<Payload>>> + Send>>;
fn reply(req: Request<Incoming>) -> Reply {
    Box::pin(async move {
        let (input, output) = sizes(req.uri().path()).ok_or("bad script")?;
        let cost = req.uri().path().starts_with("/cost/");
        if cost {
            cost::check(req.into_body(), input).await?;
        } else {
            check(req.into_body(), input).await?;
        }
        Ok(Response::new(Payload(output)))
    })
}
trait Socket: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Socket for T {}
async fn serve(
    io: impl Socket,
    tls: Option<TlsAcceptor>,
    exec: impl Http2ServerConnExec<Reply, Payload>,
    matched: bool,
) -> Result<()> {
    let io: Box<dyn Socket> = if let Some(tls) = tls {
        let s = tls.accept(io).await?;
        assert_eq!(s.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        Box::new(s)
    } else {
        Box::new(io)
    };
    hyper::server::conn::http2::Builder::new(exec)
        .initial_stream_window_size(if matched { 65535 } else { MIB as u32 })
        .initial_connection_window_size(if matched {
            MIB as u32
        } else {
            (8 * MIB) as u32
        })
        .serve_connection(TokioIo::new(io), service_fn(reply))
        .await?;
    Ok(())
}
fn signal(text: impl std::fmt::Display) {
    println!("{text}");
    std::io::stdout().flush().unwrap()
}
fn server(arm: &str, cert: &str, workers: usize, matched: bool, cost: bool) -> Result<()> {
    let tls = if cert != "-" {
        let own = rcgen::generate_simple_self_signed(["localhost".to_owned()])?;
        std::fs::write(cert, own.cert.der())?;
        let key = PrivatePkcs8KeyDer::from(own.signing_key.serialize_der());
        let mut cfg = ritsu_tls::server_config(vec![own.cert.der().clone()], key.into())?;
        cfg.alpn_protocols = vec![b"h2".to_vec()];
        Some(TlsAcceptor::from(Arc::new(cfg)))
    } else {
        None
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let accept = || -> Result<_> {
        let (s, _) = listener.accept()?;
        s.set_nonblocking(true)?;
        s.set_nodelay(true)?;
        Ok((s, tls.clone()))
    };
    let port = listener.local_addr()?.port();
    if cost {
        signal(format_args!("listen,{},{port}", std::process::id()));
    } else {
        signal(port);
    }
    match arm {
        "tokio" => {
            let rt = runtime(workers)?;
            loop {
                let (s, tls) = accept()?;
                rt.spawn(async move {
                    let s = tokio::net::TcpStream::from_std(s).unwrap();
                    serve(s, tls, TokioExecutor::new(), matched).await.unwrap()
                });
            }
        }
        "ritsu" => {
            let rt = ritsu::Runtime::new(workers, 16384)?;
            let sp = rt.spawner();
            let exec = HyperExecutor::new(sp.clone());
            loop {
                let (s, tls) = accept()?;
                let e = exec.clone();
                sp.spawn(async move {
                    let s = ritsu::io::TcpStream::from_std(s).unwrap();
                    serve(Compat::new(s), tls, e, matched).await.unwrap()
                })
                .map_err(|_| "rejected")?
                .detach();
            }
        }
        "native" => {
            let rt = ritsu::Runtime::new(workers, 16384)?;
            listener.set_nonblocking(true)?;
            let listener = ritsu::io::TcpListener::from_std(listener)?;
            let stop = ritsu::sync::CancellationToken::new();
            let config = ServeConfig::default();
            if let Some(tls) = tls {
                let acceptor = ritsu_tls::Acceptor::new(tls.config().clone());
                rt.block_on(serve_requests(
                    listener,
                    rt.spawner(),
                    config,
                    stop,
                    move |s| {
                        let a = acceptor.clone();
                        async move {
                            let io = a.accept(s).await?;
                            assert_eq!(io.alpn_protocol(), Some(&b"h2"[..]));
                            Ok((io, Protocol::H2))
                        }
                    },
                    native_reply,
                ))?;
            } else {
                rt.block_on(serve_requests(
                    listener,
                    rt.spawner(),
                    config,
                    stop,
                    move |s| async move {
                        if cost {
                            s.set_nodelay(true)?;
                        }
                        Ok((s, Protocol::H2))
                    },
                    native_reply,
                ))?;
            }
            Err("native server stopped".into())
        }
        _ => Err("unknown arm".into()),
    }
}
fn runtime(n: usize) -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(n)
        .enable_all()
        .build()?)
}
type Sender = SendRequest<Payload>;
async fn open(
    port: u16,
    tls: Option<&TlsConnector>,
    drivers: &mut tokio::task::JoinSet<hyper::Result<()>>,
) -> Result<Sender> {
    let socket = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    socket.set_nodelay(true)?;
    let io: Box<dyn Socket> = if let Some(tls) = tls {
        let s = tls.connect("localhost".try_into()?, socket).await?;
        assert_eq!(s.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        Box::new(s)
    } else {
        Box::new(socket)
    };
    let (tx, conn) = Builder::new(TokioExecutor::new())
        .initial_stream_window_size(MIB as u32)
        .initial_connection_window_size((8 * MIB) as u32)
        .handshake(TokioIo::new(io))
        .await?;
    drivers.spawn(conn);
    Ok(tx)
}
async fn request(tx: &mut Sender, name: &str, tls: bool) -> Result<Incoming> {
    let upload = name == "upload";
    let scheme = if tls { "https" } else { "http" };
    let req = Request::builder()
        .method(if upload { "POST" } else { "GET" })
        .uri(format!("{scheme}://localhost/{name}"))
        .body(Payload(if upload { MIB } else { 0 }))?;
    tx.ready().await?;
    let res = tx.send_request(req).await?;
    if res.status() != 200 {
        return Err("not 200".into());
    }
    Ok(res.into_body())
}
#[derive(Clone, Copy)]
struct Script {
    connections: usize,
    streams: usize,
    repeats: usize,
    rate: usize,
    batch: usize,
    name: &'static str,
}
impl Script {
    fn parse(line: &str) -> Result<Self> {
        let mut fields = line.split(',');
        let name = match fields.next() {
            Some("upload") => "upload",
            Some("download") => "download",
            Some("download1m") => "download1m",
            Some("idle") => "idle",
            Some("small") => "small",
            Some("reply125") => "reply125",
            Some("mixed") => "mixed",
            _ => return Err("bad workload".into()),
        };
        let mut number = || -> Result<usize> { Ok(fields.next().ok_or("short script")?.parse()?) };
        let s = Self {
            name,
            connections: number()?,
            streams: number()?,
            repeats: number()?,
            rate: number()?,
            batch: number()?,
        };
        if fields.next().is_some() || [s.connections, s.streams, s.repeats, s.batch].contains(&0) {
            return Err("bad script".into());
        }
        Ok(s)
    }
    fn offset(self, index: usize) -> Duration {
        Duration::from_secs_f64((index / self.batch * self.batch) as f64 / self.rate as f64)
    }
    async fn slot(
        self,
        mut tx: Sender,
        tls: bool,
        start: Instant,
        index: usize,
    ) -> Result<Vec<(u128, u128)>> {
        let mut samples = Vec::with_capacity(self.repeats);
        for i in 0..self.repeats {
            let due = if self.rate == 0 {
                Instant::now()
            } else {
                let due = start + self.offset(index + i * self.streams * self.connections);
                tokio::time::sleep_until(due.into()).await;
                due
            };
            let lag = due.elapsed();
            let name = if matches!(self.name, "mixed" | "idle") {
                "small"
            } else {
                self.name
            };
            let body = request(&mut tx, name, tls).await?;
            check(
                body,
                match name {
                    "download" => GIB,
                    "download1m" => MIB,
                    "reply125" => 125,
                    _ => 64,
                },
            )
            .await?;
            samples.push((due.elapsed().as_micros(), lag.as_micros()));
        }
        Ok(samples)
    }
}
fn gate(label: &str) -> Result<()> {
    signal(label);
    if std::io::stdin().read_line(&mut String::new())? == 0 {
        return Err("controller closed".into());
    }
    Ok(())
}
async fn client(port: u16, cert: &str, s: Script) -> Result<()> {
    let tls = cert != "-";
    let connector = if tls {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(std::fs::read(cert)?))?;
        let mut cfg = ritsu_tls::client_config(roots)?;
        cfg.alpn_protocols = vec![b"h2".to_vec()];
        Some(TlsConnector::from(Arc::new(cfg)))
    } else {
        None
    };
    let mut drivers = tokio::task::JoinSet::new();
    let mut idle = Vec::new();
    if s.name == "idle" {
        for _ in 0..s.connections {
            let mut tx = open(port, connector.as_ref(), &mut drivers).await?;
            check(request(&mut tx, "small", tls).await?, 64).await?;
            idle.push(tx);
        }
    }
    let mut held = Vec::new();
    let mut senders = Vec::new();
    let active = if s.name == "idle" { 1 } else { s.connections };
    for _ in 0..active {
        let mut tx = open(port, connector.as_ref(), &mut drivers).await?;
        check(request(&mut tx, "small", tls).await?, 64).await?;
        if s.name == "mixed" {
            let mut download = request(&mut tx, "download", tls).await?;
            let first = download.frame().await.ok_or("missing download")??;
            if first.data_ref().is_none_or(Bytes::is_empty) {
                return Err("missing download data".into());
            }
            held.push(download);
        }
        senders.extend(std::iter::repeat_n(tx, s.streams));
    }
    gate("ready")?;
    let start = Instant::now();
    let mut tasks = Vec::new();
    for (index, tx) in senders.iter().enumerate() {
        tasks.push(tokio::spawn(s.slot(tx.clone(), tls, start, index)));
    }
    let mut lat = Vec::new();
    let mut lag = Vec::new();
    for task in tasks {
        for (a, b) in task.await?? {
            lat.push(a);
            lag.push(b)
        }
    }
    let elapsed = start.elapsed();
    gate("done")?;
    // Keep senders alive until every driver has stopped. A finished driver
    // before cancellation means the connection did not survive the sample.
    drivers.abort_all();
    while let Some(result) = drivers.join_next().await {
        match result {
            Err(e) if e.is_cancelled() => (),
            Err(e) => return Err(e.into()),
            Ok(Err(e)) => return Err(e.into()),
            Ok(Ok(())) => return Err("early connection shutdown".into()),
        }
    }
    lat.sort_unstable();
    lag.sort_unstable();
    let q = |v: &[u128], p: usize| v[(v.len() * p).div_ceil(1000) - 1];
    signal(format!(
        "{},{},{},{},{},{}",
        lat.len(),
        elapsed.as_nanos(),
        q(&lat, 500),
        q(&lat, 990),
        q(&lat, 999),
        q(&lag, 990)
    ));
    drop(idle);
    drop(held);
    Ok(())
}
#[test]
fn recorded_schedules() {
    for line in include_str!("../../../h2.csv")
        .lines()
        .chain(include_str!("../../../h2-native.csv").lines())
    {
        let script = Script::parse(line).unwrap();
        if script.rate != 0 {
            assert_eq!(script.offset(script.batch - 1), Duration::ZERO);
            assert_eq!(script.offset(script.rate), Duration::from_secs(1));
        }
    }
    for bad in [
        "",
        "small,1,0,1,0,1",
        "small,1,1,1,512,0",
        "other,1,1,1,0,1",
    ] {
        assert!(Script::parse(bad).is_err());
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    match args[1].as_str() {
        "cost-server" => server(&args[2], "-", 1, true, true),
        "cost-peer" if args[4] == "count" => {
            runtime(1)?.block_on(cost::count(args[2].parse()?, &args[3]))
        }
        "cost-peer" => cost::screen(args[2].parse()?, &args[3], args[4] == "smoke"),
        "client" => {
            runtime(2)?.block_on(client(args[2].parse()?, &args[3], Script::parse(&args[4])?))
        }
        arm => server(
            arm,
            &args[2],
            args[3].parse()?,
            args.get(4).is_some_and(|v| v == "matched"),
            false,
        ),
    }
}
