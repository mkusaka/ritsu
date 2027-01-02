use super::*;
use std::net::Ipv4Addr;
use tokio::task::{JoinHandle, JoinSet};

struct Peer {
    h1: bool,
    port: u16,
    tls: Option<TlsConnector>,
    bulk: bool,
    short_upload_frames: bool,
}

enum Sender {
    H1(http1::SendRequest<Body>),
    H2(http2::SendRequest<Body>),
}
impl Sender {
    fn fork(&self) -> Result<Self> {
        match self {
            Self::H2(tx) => Ok(Self::H2(tx.clone())),
            _ => Err("cannot multiplex H1".into()),
        }
    }
    async fn send(&mut self, req: Request<Body>) -> Result<Incoming> {
        let (version, res) = match self {
            Self::H1(tx) => {
                tx.ready().await?;
                (Version::HTTP_11, tx.send_request(req).await?)
            }
            Self::H2(tx) => {
                tx.ready().await?;
                (Version::HTTP_2, tx.send_request(req).await?)
            }
        };
        if res.version() != version || res.status() != 200 {
            return Err(format!(
                "expected {version:?} 200, got {:?} {}",
                res.version(),
                res.status()
            )
            .into());
        }
        Ok(res.into_body())
    }
}

impl Peer {
    async fn open(&self) -> Result<(Sender, JoinHandle<hyper::Result<()>>)> {
        let socket = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).await?;
        socket.set_nodelay(true)?;
        let io: Box<dyn Socket> = if let Some(tls) = &self.tls {
            let io = tls.connect("localhost".try_into()?, socket).await?;
            let alpn = if self.h1 {
                b"http/1.1".as_slice()
            } else {
                b"h2"
            };
            if io.get_ref().1.alpn_protocol() != Some(alpn) {
                return Err("bad peer ALPN".into());
            }
            Box::new(io)
        } else {
            Box::new(socket)
        };
        let io = TokioIo::new(io);
        if self.h1 {
            let (tx, conn) = http1::handshake(io).await?;
            Ok((Sender::H1(tx), tokio::spawn(conn)))
        } else {
            let (tx, conn) = http2::Builder::new(TokioExecutor::new())
                .initial_stream_window_size(if self.bulk { MIB as u32 } else { 65535 })
                .initial_connection_window_size(if self.bulk {
                    8 * MIB as u32
                } else {
                    MIB as u32
                })
                .handshake(io)
                .await?;
            Ok((Sender::H2(tx), tokio::spawn(conn)))
        }
    }

    async fn warm(&self) -> Result<(Sender, JoinHandle<hyper::Result<()>>)> {
        let (mut tx, driver) = self.open().await?;
        self.service(&mut tx, "/small").await?;
        Ok((tx, driver))
    }

    fn request(&self, path: &str, input: Body, post: bool) -> Result<Request<Body>> {
        let scheme = if self.tls.is_some() { "https" } else { "http" };
        let uri = if self.h1 {
            path.to_owned()
        } else {
            format!("{scheme}://localhost{path}")
        };
        let mut req = Request::builder()
            .method(if post { "POST" } else { "GET" })
            .uri(uri)
            .header("host", "localhost");
        if path == "/duplex" {
            req = req.header("te", "trailers");
        }
        if path == "/upload" {
            req = req.header("content-length", MIB);
        }
        Ok(req.body(input)?)
    }

    async fn service(&self, tx: &mut Sender, path: &str) -> Result<()> {
        if path == "/duplex" {
            return self.duplex(tx).await?.finish().await;
        }
        let (input, mut left) = size(path).ok_or("unknown workload")?;
        let body = if input == MIB && self.short_upload_frames {
            StreamBody::new(futures_util::stream::iter(
                (0..MIB / (8 * KIB)).map(|_| Ok(Frame::data(Bytes::from_static(&DATA[..8 * KIB])))),
            ))
            .boxed_unsync()
        } else {
            body(input)
        };
        let mut response = tx.send(self.request(path, body, input != 0)?).await?;
        while let Some(frame) = response.frame().await {
            if !consume(
                &mut left,
                &frame?.into_data().map_err(|_| "unexpected trailer")?,
            ) {
                return Err("incorrect response bytes or length".into());
            }
        }
        if left != 0 {
            return Err("short response".into());
        }
        Ok(())
    }

    async fn duplex(&self, tx: &mut Sender) -> Result<Duplex> {
        let (send, recv) = mpsc::channel(1);
        let frames = futures_util::stream::unfold(recv, |mut recv| async move {
            recv.recv().await.map(|f| (Ok(f), recv))
        });
        send.send(record(0)).await?;
        let mut response = Records(
            tx.send(self.request("/duplex", StreamBody::new(frames).boxed_unsync(), true)?)
                .await?,
            Bytes::new(),
        );
        response.read(0).await?;
        Ok(Duplex(send, response))
    }
}

fn record(idx: u8) -> Frame<Bytes> {
    Frame::data(Bytes::from(vec![idx; RECORD]))
}

struct Duplex(mpsc::Sender<Frame<Bytes>>, Records);
impl Duplex {
    async fn finish(self) -> Result<()> {
        let Self(send, mut response) = self;
        for idx in 1..RECORDS {
            send.send(record(idx)).await?;
            response.read(idx).await?;
        }
        drop(send);
        response.finish(true).await
    }
}

async fn retire(driver: JoinHandle<hyper::Result<()>>, closed_ok: bool) -> Result<()> {
    driver.abort();
    match driver.await {
        Err(e) if e.is_cancelled() => Ok(()),
        Ok(Ok(())) if closed_ok => Ok(()),
        Ok(Ok(())) => Err("persistent connection closed early".into()),
        Ok(Err(e)) => Err(e.into()),
        Err(e) => Err(e.into()),
    }
}

pub(super) struct Script {
    path: &'static str,
    connections: usize,
    slots: usize,
    repeats: usize,
    gap: Duration,
    churn: bool,
    mixed: bool,
    memory: bool,
}

impl Script {
    pub(super) fn new(
        name: &str,
        connections: usize,
        slots: usize,
        repeats: usize,
        gap: u64,
    ) -> Result<Self> {
        if [connections, slots, repeats].contains(&0) {
            return Err("empty cell".into());
        }
        let path = match name {
            "small" | "burst100" | "mixed" | "churn" => "/small",
            "reply16k" => "/reply16k",
            "upload" => "/upload",
            "bulk" => "/bulk",
            "duplex" | "memory" => "/duplex",
            _ => return Err("unknown cell".into()),
        };
        Ok(Self {
            path,
            connections,
            slots,
            repeats,
            gap: Duration::from_micros(gap),
            churn: name == "churn",
            mixed: name == "mixed",
            memory: name == "memory",
        })
    }
}

async fn memory(peer: &Peer, s: Script) -> Result<()> {
    let (mut warm, driver) = peer.open().await?;
    peer.service(&mut warm, "/small").await?;
    drop(warm);
    retire(driver, true).await?;
    gate("empty")?;
    let mut links = Vec::new();
    for _ in 0..s.connections {
        let (mut tx, driver) = peer.open().await?;
        peer.service(&mut tx, "/small").await?;
        links.push((tx, driver));
    }
    gate("idle")?;
    let mut tasks = JoinSet::new();
    let mut held = Vec::with_capacity(s.connections * s.slots);
    for (tx, _) in &mut links {
        for _ in 1..s.slots {
            held.push(peer.duplex(&mut tx.fork()?).await?);
        }
        held.push(peer.duplex(tx).await?);
    }
    gate("held")?;
    for rpc in held {
        tasks.spawn(rpc.finish());
    }
    while let Some(done) = tasks.join_next().await {
        done??;
    }
    gate("drained")?;
    for (tx, driver) in links {
        retire(driver, false).await?;
        drop(tx);
    }
    Ok(())
}

type PacerStart = (Instant, Vec<mpsc::Sender<Instant>>);

fn release_batches(
    start: Instant,
    gap: Duration,
    repeats: usize,
    queues: &[mpsc::Sender<Instant>],
) -> Result<()> {
    // Same isolated pacer as the core protocol control, with a cohort per deadline.
    let spin = Duration::from_micros(25);
    for i in 0..repeats {
        let due = start + gap * u32::try_from(i)?;
        std::thread::sleep(
            due.saturating_duration_since(Instant::now())
                .saturating_sub(spin),
        );
        while Instant::now() < due {
            std::hint::spin_loop();
        }
        for queue in queues {
            queue.try_send(due)?;
        }
    }
    Ok(())
}

pub(super) async fn run(h1: bool, port: u16, cert: &str, s: Script) -> Result<()> {
    let tls = if cert != "-" {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(std::fs::read(cert)?))?;
        let mut cfg = ritsu_tls::client_config(roots)?;
        cfg.alpn_protocols = vec![if h1 {
            b"http/1.1".to_vec()
        } else {
            b"h2".to_vec()
        }];
        Some(TlsConnector::from(Arc::new(cfg)))
    } else {
        None
    };
    let peer = Arc::new(Peer {
        h1,
        port,
        tls,
        bulk: s.path == "/bulk",
        short_upload_frames: std::env::var_os("H2_GATE_SHORT_UPLOAD").is_some(),
    });
    if s.memory {
        return memory(&peer, s).await;
    }
    let mut stalled = None;
    let mut channels = Vec::new();
    let mut drivers = Vec::new();
    let mut warmed = Vec::new();
    for i in (0..s.connections).step_by(64) {
        warmed.extend(
            futures_util::future::try_join_all((i..s.connections.min(i + 64)).map(|_| peer.warm()))
                .await?,
        );
    }
    for (i, (tx, driver)) in warmed.into_iter().enumerate() {
        if s.mixed && i == 0 {
            let mut stall = if h1 {
                let (tx, driver) = peer.open().await?;
                drivers.push(driver);
                tx
            } else {
                tx.fork()?
            };
            let mut bulk = stall.send(peer.request("/bulk", body(0), false)?).await?;
            let first = bulk.frame().await.ok_or("missing stalled response")??;
            if first.data_ref().is_none_or(Bytes::is_empty) {
                return Err("missing stalled DATA".into());
            }
            stalled = Some((stall, bulk));
        }
        if s.churn {
            drop(tx);
            retire(driver, true).await?;
            channels.push(None);
        } else {
            for _ in 1..s.slots {
                channels.push(Some(tx.fork()?));
            }
            channels.push(Some(tx));
            drivers.push(driver);
        }
    }
    let (control, pace) = std::sync::mpsc::channel::<PacerStart>();
    let pacer = (!s.gap.is_zero())
        .then(|| {
            let (gap, repeats) = (s.gap, s.repeats);
            std::thread::Builder::new()
                .name("protocol-pacer".into())
                .spawn(move || -> Result<()> {
                    let (start, queues) = pace.recv()?;
                    release_batches(start, gap, repeats, &queues)?;
                    // Keep the pacer in both CPU snapshots, including after its last send.
                    let _ = pace.recv();
                    Ok(())
                })
        })
        .transpose()?;
    gate("ready")?;
    let start = Instant::now()
        + if s.gap.is_zero() {
            Duration::ZERO
        } else {
            Duration::from_millis(50)
        };
    let mut tasks = JoinSet::new();
    let mut queues = Vec::new();
    for mut tx in channels {
        let mut queue = if pacer.is_some() {
            let (send, recv) = mpsc::channel::<Instant>(s.repeats);
            queues.push(send);
            Some(recv)
        } else {
            None
        };
        let peer = peer.clone();
        let (path, repeats) = (s.path, s.repeats);
        tasks.spawn(async move {
            let mut times = Vec::with_capacity(repeats);
            let mut previous = start;
            for _ in 0..repeats {
                let (due, lag) = if let Some(queue) = &mut queue {
                    let due = queue.recv().await.ok_or("pacer ended early")?;
                    (due, due.max(previous).elapsed().as_nanos())
                } else {
                    (Instant::now(), 0)
                };
                if let Some(tx) = &mut tx {
                    peer.service(tx, path).await?;
                } else {
                    let (mut tx, driver) = peer.open().await?;
                    peer.service(&mut tx, path).await?;
                    drop(tx);
                    retire(driver, true).await?;
                }
                previous = Instant::now();
                times.push((previous.duration_since(due).as_nanos(), lag));
            }
            Ok::<_, Fault>((tx, times))
        });
    }
    if pacer.is_some() {
        control.send((start, queues))?;
    }
    let mut senders = Vec::new();
    let mut lat = Vec::new();
    let mut lag = Vec::new();
    while let Some(result) = tasks.join_next().await {
        let (tx, times) = result??;
        senders.push(tx);
        for (a, b) in times {
            lat.push(a);
            lag.push(b);
        }
    }
    let elapsed = start.elapsed().as_nanos();
    gate("done")?;
    drop(control);
    if let Some(pacer) = pacer {
        pacer.join().map_err(|_| "pacer panicked")??;
    }
    for driver in drivers {
        retire(driver, false).await?;
    }
    drop(stalled);
    drop(senders);
    lat.sort_unstable();
    lag.sort_unstable();
    let q = |xs: &[u128], p: usize| xs[(xs.len() * p).div_ceil(1000) - 1];
    println!(
        "{},{},{},{},{},{}",
        lat.len(),
        elapsed,
        q(&lat, 500),
        q(&lat, 990),
        q(&lat, 999),
        q(&lag, 990)
    );
    Ok(())
}

#[test]
fn workload_shape_and_upload_validation() {
    assert!(Script::new("duplex", 0, 1, 1, 0).is_err());
    assert!(Script::new("memory", 2, 16, 1, 0).unwrap().memory);
    let mut left = DATA.len();
    assert!(!consume(&mut left, &[0]));
    assert!(consume(&mut left, &DATA));
    assert!(!consume(&mut left, &DATA));
}
