//! HTTP/2 server pilot and independent replay client. See docs/http2-measure.md.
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
use receive::{Error, Result};
use ritsu_compat::{Compat, HyperExecutor};
use std::{
    convert::Infallible,
    future::Future,
    io::Write,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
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
type Reply = Pin<Box<dyn Future<Output = Result<Response<Payload>>> + Send>>;
fn reply(req: Request<Incoming>) -> Reply {
    Box::pin(async move {
        let (input, output) = match req.uri().path() {
            "/upload" => (MIB, 64),
            "/download" => (0, GIB),
            "/small" => (0, 64),
            _ => return Err(Error::from("bad script")),
        };
        check(req.into_body(), input).await?;
        Ok(Response::new(Payload(output)))
    })
}
trait Socket: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Socket for T {}
async fn serve(
    io: impl Socket,
    tls: Option<TlsAcceptor>,
    exec: impl Http2ServerConnExec<Reply, Payload>,
) -> Result<()> {
    let io: Box<dyn Socket> = if let Some(tls) = tls {
        let s = tls.accept(io).await?;
        assert_eq!(s.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        Box::new(s)
    } else {
        Box::new(io)
    };
    hyper::server::conn::http2::Builder::new(exec)
        .initial_stream_window_size(MIB as u32)
        .initial_connection_window_size((8 * MIB) as u32)
        .serve_connection(TokioIo::new(io), service_fn(reply))
        .await?;
    Ok(())
}
fn signal(text: impl std::fmt::Display) {
    println!("{text}");
    std::io::stdout().flush().unwrap()
}
fn server(arm: &str, cert: &str, workers: usize) -> Result<()> {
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
    signal(listener.local_addr()?.port());
    match arm {
        "tokio" => {
            let rt = runtime(workers)?;
            loop {
                let (s, tls) = accept()?;
                rt.spawn(async move {
                    let s = tokio::net::TcpStream::from_std(s).unwrap();
                    serve(s, tls, TokioExecutor::new()).await.unwrap()
                });
            }
        }
        "ritsu" | "http1" | "echo" => {
            let http1 = arm == "http1";
            let echo = arm == "echo";
            let rt = ritsu::Runtime::new(workers, 16384)?;
            let sp = rt.spawner();
            let exec = HyperExecutor::new(sp.clone());
            loop {
                let (s, tls) = accept()?;
                let e = exec.clone();
                sp.spawn(async move {
                    let s = ritsu::io::TcpStream::from_std(s).unwrap();
                    let mut io = Compat::new(s);
                    if http1 {
                        hyper::server::conn::http1::Builder::new()
                            .serve_connection(TokioIo::new(io), service_fn(reply))
                            .await
                            .unwrap();
                    } else if echo {
                        let mut frame = [0; 64];
                        while io.read_exact(&mut frame).await.is_ok() {
                            io.write_all(&frame).await.unwrap();
                        }
                    } else {
                        serve(io, tls, e).await.unwrap()
                    }
                })
                .map_err(|_| "rejected")?
                .detach();
            }
        }
        "native" => Err("native server not implemented".into()),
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
            Some("small") => "small",
            Some("mixed") => "mixed",
            Some("http1") => "http1",
            Some("echo") => "echo",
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
            let name = if self.name == "mixed" {
                "small"
            } else {
                self.name
            };
            let body = request(&mut tx, name, tls).await?;
            check(body, if name == "download" { GIB } else { 64 }).await?;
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
async fn guard(port: u16, s: Script) -> Result<()> {
    enum Guard {
        Http(hyper::client::conn::http1::SendRequest<Payload>),
        Echo(tokio::net::TcpStream),
    }
    let socket = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    socket.set_nodelay(true)?;
    let mut lat = Vec::with_capacity(s.repeats);
    let mut transport = if s.name == "http1" {
        let (tx, conn) = hyper::client::conn::http1::handshake(TokioIo::new(socket)).await?;
        tokio::spawn(conn);
        Guard::Http(tx)
    } else {
        Guard::Echo(socket)
    };
    let mut start = Instant::now();
    // The first exchange warms the connection before the controller gate.
    for i in 0..=s.repeats {
        if i == 1 {
            gate("ready")?;
            start = Instant::now();
        }
        let sent = Instant::now();
        match &mut transport {
            Guard::Http(tx) => {
                tx.ready().await?;
                let request = Request::builder()
                    .uri("/small")
                    .header("host", "localhost")
                    .body(Payload(0))?;
                let response = tx.send_request(request).await?;
                if response.status() != 200 {
                    return Err("not 200".into());
                }
                check(response.into_body(), 64).await?;
            }
            Guard::Echo(socket) => {
                socket.write_all(&CHUNK[..64]).await?;
                let mut frame = [0; 64];
                socket.read_exact(&mut frame).await?;
                if frame != CHUNK[..64] {
                    return Err("bad echo".into());
                }
            }
        }
        if i != 0 {
            lat.push(sent.elapsed().as_micros());
        }
    }
    let elapsed = start.elapsed();
    gate("done")?;
    report(lat, vec![0], elapsed);
    Ok(())
}

async fn client(port: u16, cert: &str, s: Script) -> Result<()> {
    if matches!(s.name, "http1" | "echo") {
        return guard(port, s).await;
    }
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
    let mut held = Vec::new();
    let mut senders = Vec::new();
    for _ in 0..s.connections {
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
    report(lat, lag, elapsed);
    drop(held);
    Ok(())
}

fn report(mut lat: Vec<u128>, mut lag: Vec<u128>, elapsed: Duration) {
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
}
#[test]
fn recorded_schedules() {
    for line in include_str!("../../../h2.csv").lines() {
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
        "client" => {
            runtime(2)?.block_on(client(args[2].parse()?, &args[3], Script::parse(&args[4])?))
        }
        arm => server(arm, &args[2], args[3].parse()?),
    }
}
