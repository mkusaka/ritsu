//! Echo server for one runtime variant. perf/defaults.py drives it together
//! with defaults_client, which is the same load generator for every variant.
//!
//! Commands on stdin: `noise` starts the background load of the scenario,
//! `mark` prints CPU counters, `quit` exits. The main thread only waits for
//! commands and is left out of the counters.
#![forbid(unsafe_code)]
#[path = "../defaults_support.rs"]
mod support;
use std::{
    future::{poll_fn, Future},
    io::{self, BufRead, Write},
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const HOUR: Duration = Duration::from_secs(3600);

/// The operations a scenario needs from a runtime.
trait Host: Clone + Send + Sync + 'static {
    type Sender: Send + 'static;
    type Receiver: Send + 'static;
    type Unix: Socket;
    type Tcp: Socket;
    /// Ritsu honours the worker. Tokio cannot place a task.
    fn spawn_on(&self, worker: usize, job: impl Future<Output = ()> + Send + 'static);
    fn sleep(time: Duration) -> impl Future<Output = ()> + Send;
    fn within<T: Send>(
        time: Duration,
        job: impl Future<Output = T> + Send,
    ) -> impl Future<Output = Option<T>> + Send;
    fn yield_now() -> impl Future<Output = ()> + Send;
    fn channel() -> (Self::Sender, Self::Receiver);
    fn send(tx: &mut Self::Sender, value: u64) -> impl Future<Output = bool> + Send;
    fn recv(rx: &mut Self::Receiver) -> impl Future<Output = Option<u64>> + Send;
    fn unix(
        path: String,
        accepted: impl FnMut(Self::Unix) + Send,
    ) -> impl Future<Output = ()> + Send;
    fn tcp(accepted: impl FnMut(Self::Tcp) + Send) -> impl Future<Output = ()> + Send;
}

trait Socket: Send + 'static {
    fn read(&mut self, frame: &mut [u8]) -> impl Future<Output = io::Result<()>> + Send;
    fn write(&mut self, frame: &[u8]) -> impl Future<Output = io::Result<()>> + Send;
}

macro_rules! ritsu_socket {
    ($($socket:ty),*) => {$(
        impl Socket for $socket {
            async fn read(&mut self, frame: &mut [u8]) -> io::Result<()> {
                self.read_exact(frame).await
            }
            async fn write(&mut self, frame: &[u8]) -> io::Result<()> {
                self.write_all(frame).await
            }
        }
    )*};
}
ritsu_socket!(ritsu::io::UnixStream, ritsu::io::TcpStream);

struct TokioSocket<S>(S);
impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Socket for TokioSocket<S> {
    async fn read(&mut self, frame: &mut [u8]) -> io::Result<()> {
        let mut frame = ReadBuf::new(frame);
        while frame.remaining() > 0 {
            let before = frame.remaining();
            poll_fn(|cx| Pin::new(&mut self.0).poll_read(cx, &mut frame)).await?;
            if frame.remaining() == before {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(())
    }
    async fn write(&mut self, mut frame: &[u8]) -> io::Result<()> {
        while !frame.is_empty() {
            let sent = poll_fn(|cx| Pin::new(&mut self.0).poll_write(cx, frame)).await?;
            if sent == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            frame = &frame[sent..];
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Ritsu {
    spawner: ritsu::runtime::Spawner,
    movable: bool,
}

impl Host for Ritsu {
    type Sender = ritsu::channel::Sender<u64>;
    type Receiver = ritsu::channel::Receiver<u64>;
    type Unix = ritsu::io::UnixStream;
    type Tcp = ritsu::io::TcpStream;
    fn spawn_on(&self, worker: usize, job: impl Future<Output = ()> + Send + 'static) {
        let task = if self.movable {
            self.spawner.spawn_preferred(worker, job)
        } else {
            self.spawner.spawn_on(worker, job)
        };
        task.map_err(|e| e.kind()).unwrap().detach();
    }
    async fn sleep(time: Duration) {
        ritsu::time::sleep(time).await
    }
    async fn within<T: Send>(time: Duration, job: impl Future<Output = T> + Send) -> Option<T> {
        ritsu::time::timeout(time, job).await.ok()
    }
    async fn yield_now() {
        ritsu::coop::yield_now().await
    }
    fn channel() -> (Self::Sender, Self::Receiver) {
        ritsu::channel::bounded(8)
    }
    async fn send(tx: &mut Self::Sender, value: u64) -> bool {
        tx.send(value).await.is_ok()
    }
    async fn recv(rx: &mut Self::Receiver) -> Option<u64> {
        rx.recv().await.ok()
    }
    async fn unix(path: String, mut accepted: impl FnMut(Self::Unix) + Send) {
        let listener = ritsu::io::UnixListener::bind(&path).unwrap();
        println!("listening {path}");
        loop {
            accepted(listener.accept().await.unwrap());
        }
    }
    async fn tcp(mut accepted: impl FnMut(Self::Tcp) + Send) {
        let listener = ritsu::io::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        println!("listening {}", listener.local_addr().unwrap());
        loop {
            let socket = listener.accept().await.unwrap().0;
            socket.set_nodelay(true).unwrap();
            accepted(socket);
        }
    }
}

#[derive(Clone)]
struct Tokio(tokio::runtime::Handle);

impl Host for Tokio {
    type Sender = tokio::sync::mpsc::Sender<u64>;
    type Receiver = tokio::sync::mpsc::Receiver<u64>;
    type Unix = TokioSocket<tokio::net::UnixStream>;
    type Tcp = TokioSocket<tokio::net::TcpStream>;
    fn spawn_on(&self, _worker: usize, job: impl Future<Output = ()> + Send + 'static) {
        self.0.spawn(job);
    }
    async fn sleep(time: Duration) {
        tokio::time::sleep(time).await
    }
    async fn within<T: Send>(time: Duration, job: impl Future<Output = T> + Send) -> Option<T> {
        tokio::time::timeout(time, job).await.ok()
    }
    async fn yield_now() {
        tokio::task::yield_now().await
    }
    fn channel() -> (Self::Sender, Self::Receiver) {
        tokio::sync::mpsc::channel(8)
    }
    async fn send(tx: &mut Self::Sender, value: u64) -> bool {
        tx.send(value).await.is_ok()
    }
    async fn recv(rx: &mut Self::Receiver) -> Option<u64> {
        rx.recv().await
    }
    async fn unix(path: String, mut accepted: impl FnMut(Self::Unix) + Send) {
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        println!("listening {path}");
        loop {
            accepted(TokioSocket(listener.accept().await.unwrap().0));
        }
    }
    async fn tcp(mut accepted: impl FnMut(Self::Tcp) + Send) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        println!("listening {}", listener.local_addr().unwrap());
        loop {
            let socket = listener.accept().await.unwrap().0;
            socket.set_nodelay(true).unwrap();
            accepted(TokioSocket(socket));
        }
    }
}

/// The first byte of a reply names the worker that owns the connection, so
/// the client can report owners of background load separately. With stealing
/// it only names the preferred worker.
async fn echo(mut socket: impl Socket, owner: usize, payload: usize) {
    let mut frame = vec![0; payload];
    while socket.read(&mut frame).await.is_ok() {
        frame[0] = owner as u8;
        if socket.write(&frame).await.is_err() {
            return;
        }
    }
}

/// Each request arms and cancels a timeout and makes a round trip through a
/// task on another worker.
async fn mixed<H: Host>(
    mut socket: impl Socket,
    owner: usize,
    payload: usize,
    mut tx: H::Sender,
    mut rx: H::Receiver,
) {
    let mut frame = vec![0; payload];
    while let Some(Ok(())) = H::within(HOUR, socket.read(&mut frame)).await {
        let value = u64::from_le_bytes(frame[8..16].try_into().unwrap());
        assert!(H::send(&mut tx, value).await);
        assert_eq!(H::recv(&mut rx).await, Some(value));
        frame[0] = owner as u8;
        if socket.write(&frame).await.is_err() {
            return;
        }
    }
}

async fn relay<H: Host>(mut tx: H::Sender, mut rx: H::Receiver) {
    while let Some(value) = H::recv(&mut rx).await {
        if !H::send(&mut tx, value).await {
            return;
        }
    }
}

fn spin(time: Duration) {
    let start = Instant::now();
    while start.elapsed() < time {
        std::hint::spin_loop();
    }
}

type Lateness = Arc<Mutex<Vec<u32>>>;

async fn ticker<H: Host>(period: Duration, late: Lateness) {
    loop {
        let start = Instant::now();
        H::sleep(period).await;
        let extra = start.elapsed().saturating_sub(period).as_micros();
        late.lock().unwrap().push(extra as u32);
    }
}

#[derive(Clone)]
struct Options {
    workers: usize,
    payload: usize,
    mode: String,
    timers: String,
    path: String,
}

fn serve<H: Host>(host: H, options: Options) {
    let late = Lateness::default();
    let count = if options.timers == "none" { 0 } else { 1000 };
    for i in 0..count {
        match options.timers.as_str() {
            "far" => host.spawn_on(i % options.workers, H::sleep(HOUR)),
            // 1,000 tasks at 100 ms are 10,000 expirations each second.
            "tick" => host.spawn_on(
                i % options.workers,
                ticker::<H>(Duration::from_millis(100), late.clone()),
            ),
            other => panic!("unknown timers {other}"),
        }
    }
    if options.mode == "mixed" {
        for i in 0..100 {
            let job = ticker::<H>(Duration::from_millis(10), late.clone());
            host.spawn_on(i % options.workers, job);
        }
    }
    if options.path == "tcp" {
        let accepted = handler::<H, _>(host.clone(), options.clone());
        host.spawn_on(0, H::tcp(accepted));
    } else {
        let accepted = handler::<H, _>(host.clone(), options.clone());
        host.spawn_on(0, H::unix(options.path.clone(), accepted));
    }
    for line in io::stdin().lock().lines() {
        match line.unwrap().as_str() {
            "noise" => noise(&host, &options.mode),
            "mark" => println!("{} {}", counters(), lateness(&late)),
            "quit" => break,
            other => panic!("unknown command {other}"),
        }
        io::stdout().flush().unwrap();
    }
    // Shutdown is not part of this comparison.
    std::process::exit(0);
}

fn handler<H: Host, S: Socket>(host: H, options: Options) -> impl FnMut(S) + Send {
    let mut next = 0;
    move |socket| {
        let pile = options.mode.starts_with("one");
        let owner = if pile { 0 } else { next % options.workers };
        if options.mode == "mixed" {
            let (tx, peer_rx) = H::channel();
            let (peer_tx, rx) = H::channel();
            host.spawn_on((owner + 1) % options.workers, relay::<H>(peer_tx, peer_rx));
            let job = mixed::<H>(socket, owner, options.payload, tx, rx);
            if next == 0 {
                println!("future {}", std::mem::size_of_val(&job));
            }
            host.spawn_on(owner, job);
        } else {
            let job = echo(socket, owner, options.payload);
            if next == 0 {
                println!("future {}", std::mem::size_of_val(&job));
            }
            host.spawn_on(owner, job);
        }
        next += 1;
    }
}

fn noise<H: Host>(host: &H, mode: &str) {
    if let Some(slice) = mode.strip_prefix("busy:") {
        let slice = Duration::from_micros(slice.parse().unwrap());
        for _ in 0..4 {
            host.spawn_on(0, async move {
                loop {
                    spin(slice);
                    H::yield_now().await;
                }
            });
        }
    } else if let Some(time) = mode.strip_prefix("block:") {
        let time = Duration::from_millis(time.parse().unwrap());
        host.spawn_on(0, async move {
            loop {
                std::thread::sleep(time);
                H::sleep(time).await;
            }
        });
    }
}

/// Count, p50, p99 and maximum timer lateness in microseconds since the last
/// mark.
fn lateness(late: &Lateness) -> String {
    let mut late = std::mem::take(&mut *late.lock().unwrap());
    late.sort_unstable();
    if late.is_empty() {
        return "timers 0 0 0 0".into();
    }
    let at = |percent: usize| late[(late.len() - 1) * percent / 100];
    format!("timers {} {} {} {}", late.len(), at(50), at(99), at(100))
}

/// CPU nanoseconds, voluntary and involuntary switches of every thread except
/// the main one, the thread count and resident KiB. Zeros outside Linux.
fn counters() -> String {
    let mut total = [0u64; 5];
    if cfg!(target_os = "linux") {
        let main = std::process::id().to_string();
        for entry in std::fs::read_dir("/proc/self/task").unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_str() == Some(main.as_str()) {
                continue;
            }
            let read = |name| std::fs::read_to_string(entry.path().join(name)).unwrap();
            let run = read("schedstat");
            total[0] += run
                .split_whitespace()
                .next()
                .unwrap()
                .parse::<u64>()
                .unwrap();
            let status = read("status");
            total[1] += field(&status, "voluntary_ctxt_switches:");
            total[2] += field(&status, "nonvoluntary_ctxt_switches:");
            total[3] += 1;
        }
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        total[4] = field(&status, "VmRSS:");
    }
    let [cpu, voluntary, forced, threads, rss] = total;
    format!("mark {cpu} {voluntary} {forced} {threads} {rss}")
}

fn field(status: &str, name: &str) -> u64 {
    let line = status.lines().find_map(|line| line.strip_prefix(name));
    let value = line.and_then(|line| line.split_whitespace().next());
    value.expect("missing status field").parse().unwrap()
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [label, workers, capacity, payload, mode, timers, path] = &args[..] else {
        panic!("usage: LABEL WORKERS CAPACITY PAYLOAD MODE TIMERS PATH|tcp");
    };
    let options = Options {
        workers: workers.parse().unwrap(),
        payload: payload.parse().unwrap(),
        mode: mode.clone(),
        timers: timers.clone(),
        path: path.clone(),
    };
    assert!(options.payload >= 16);
    if label == "tokio" {
        let runtime = support::tokio_runtime(options.workers);
        serve(Tokio(runtime.handle().clone()), options);
    } else {
        let movable = mode == "one-steal";
        let capacity = capacity.parse().unwrap();
        let runtime = support::ritsu_runtime(label, options.workers, capacity, movable);
        println!("polling {}", runtime.polling_workers());
        let spawner = runtime.spawner();
        serve(Ritsu { spawner, movable }, options);
    }
}
