//! Allocations, live bytes and future sizes. None of them depends on the load
//! of the machine. perf/baseline.py runs this and applies the limits.
//!
//! Prints `metric,runtime,value`. Allocation counts include reallocations,
//! which `grown` also lists alone. Everything is per operation, after a
//! warm-up of the same length, and the lowest of several repetitions. A queue
//! grows whenever a thread falls further behind than before. That depends on the
//! machine and is not in every repetition, but a cost of the code is. The
//! allocator sees the whole process, so clients of the HTTP server use blocking
//! sockets and fixed buffers.
#![forbid(unsafe_code)]
use stats_alloc::{Region, Stats, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::{pending, poll_fn, Future},
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    task::{Poll, Waker},
    thread,
    time::{Duration, Instant},
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const WORKERS: usize = 2;
const MILLION: usize = 1_000_000;
const HOUR: Duration = Duration::from_secs(3600);
const IN_FLIGHT: usize = 1000;
const OPS: usize = 10_000;
const REPEATS: usize = 5;

fn row(metric: &str, runtime: &str, value: f64) {
    println!("{metric},{runtime},{value:.3}");
}

/// Report the cost of `ops` operations.
fn cost(metric: &str, runtime: &str, ops: usize, stats: Stats) {
    let each = |count: usize| count as f64 / ops as f64;
    let total = stats.allocations + stats.reallocations;
    row(&format!("{metric}/allocations"), runtime, each(total));
    row(
        &format!("{metric}/bytes"),
        runtime,
        each(stats.bytes_allocated),
    );
    if metric.starts_with("http") || metric.starts_with("websocket") {
        row(
            &format!("{metric}/grown"),
            runtime,
            each(stats.reallocations),
        );
    }
}

/// Run the work once to warm up, then count each repetition and report the
/// one with the lowest cost.
macro_rules! counted {
    ($metric:expr, $runtime:expr, $ops:expr, $work:expr) => {{
        let mut lowest = None;
        for repeat in 0..=REPEATS {
            let region = Region::new(GLOBAL);
            $work;
            let stats = region.change();
            let calls = |s: &Stats| s.allocations + s.reallocations;
            let key = |s: &Stats| (calls(s), s.bytes_allocated);
            if repeat > 0 && lowest.as_ref().is_none_or(|low| key(&stats) < key(low)) {
                lowest = Some(stats);
            }
        }
        cost($metric, $runtime, $ops, lowest.unwrap());
    }};
}

/// Spawn and join with the given expressions, one at a time and in batches.
macro_rules! spawns {
    ($place:expr, $runtime:expr, $spawn:expr, $join:expr) => {{
        let (spawn, join) = ($spawn, $join);
        let mut tasks = Vec::with_capacity(IN_FLIGHT);
        counted!(&format!("spawn_join/{}/1", $place), $runtime, OPS, {
            for id in 0..OPS {
                assert_eq!(join(spawn(id).await).await, id);
            }
        });
        counted!(
            &format!("spawn_join/{}/{IN_FLIGHT}", $place),
            $runtime,
            OPS,
            {
                for _ in 0..OPS / IN_FLIGHT {
                    for id in 0..IN_FLIGHT {
                        tasks.push(spawn(id).await);
                    }
                    for (id, task) in tasks.drain(..).enumerate() {
                        assert_eq!(join(task).await, id);
                    }
                }
            }
        );
    }};
}

fn runtime(capacity: usize) -> ritsu::Runtime {
    ritsu::Runtime::new(WORKERS, capacity).unwrap()
}

fn tokio_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .enable_all()
        .build()
        .unwrap()
}

fn tokio_local() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

async fn ritsu_spawns(place: &'static str) {
    let spawner = ritsu::runtime::Spawner::current().unwrap();
    spawns!(
        place,
        "ritsu",
        async |id: usize| spawner.spawn(async move { id }).ok().unwrap(),
        async |task: ritsu::runtime::RemoteTask<usize>| task.await.unwrap()
    );
}

async fn tokio_spawns(place: &'static str) {
    spawns!(
        place,
        "tokio",
        async |id: usize| tokio::spawn(async move { id }),
        async |task: tokio::task::JoinHandle<usize>| task.await.unwrap()
    );
}

async fn smol_spawns(place: &'static str) {
    spawns!(
        place,
        "smol",
        async |id: usize| smol::spawn(async move { id }),
        async |task: smol::Task<usize>| task.await
    );
}

fn spawn_join() {
    let executor = ritsu::LocalExecutor::new();
    executor.run_until(async {
        spawns!(
            "local",
            "ritsu",
            async |id: usize| executor.spawn_local(async move { id }),
            async |task: ritsu::Task<usize>| task.await.unwrap()
        );
    });
    tokio::task::LocalSet::new().block_on(&tokio_local(), async {
        spawns!(
            "local",
            "tokio",
            async |id: usize| tokio::task::spawn_local(async move { id }),
            async |task: tokio::task::JoinHandle<usize>| task.await.unwrap()
        );
    });
    let executor = smol::LocalExecutor::new();
    smol::block_on(executor.run(async {
        spawns!(
            "local",
            "smol",
            async |id: usize| executor.spawn(async move { id }),
            async |task: smol::Task<usize>| task.await
        );
    }));

    let workers = runtime(1024);
    workers.block_on(ritsu_spawns("outside"));
    let task = workers.spawn(ritsu_spawns("worker")).ok().unwrap();
    workers.block_on(task).unwrap();
    let workers = tokio_runtime();
    workers.block_on(tokio_spawns("outside"));
    workers
        .block_on(workers.spawn(tokio_spawns("worker")))
        .unwrap();
    smol::block_on(smol_spawns("outside"));
    smol::block_on(smol::spawn(smol_spawns("worker")));
}

/// A task that counts its polls and leaves its waker where others find it.
#[derive(Default)]
struct Bell {
    polls: AtomicUsize,
    waker: Mutex<Option<Waker>>,
}

impl Bell {
    fn listen(self: Arc<Self>) -> impl Future<Output = ()> + Send {
        poll_fn(move |cx| {
            let mut waker = self.waker.lock().unwrap();
            if waker.is_none() {
                *waker = Some(cx.waker().clone());
            }
            self.polls.fetch_add(1, Ordering::Release);
            Poll::Pending
        })
    }

    /// Wake the task from this thread, one poll for each wake.
    fn ring(&self, times: usize) {
        for _ in 0..times {
            let before = self.polls.load(Ordering::Acquire);
            self.waker.lock().unwrap().as_ref().unwrap().wake_by_ref();
            self.wait(before);
        }
    }

    fn wait(&self, before: usize) {
        while self.polls.load(Ordering::Acquire) == before {
            thread::yield_now();
        }
    }
}

fn wakes() {
    let count = |name: &str, spawn: &dyn Fn(Arc<Bell>)| {
        let bell = Arc::<Bell>::default();
        spawn(bell.clone());
        bell.wait(0);
        counted!("wake/other_thread", name, OPS, bell.ring(OPS));
    };
    let workers = runtime(1024);
    count("ritsu", &|bell| {
        workers.spawn(bell.listen()).ok().unwrap().detach();
    });
    let workers = tokio_runtime();
    count("tokio", &|bell| {
        workers.spawn(bell.listen());
    });
    count("smol", &|bell| smol::spawn(bell.listen()).detach());
}

/// One task sends to itself, so nobody waits. Then two tasks on one thread
/// pass a value back and forth, so every receive waits.
macro_rules! messages {
    ($runtime:expr, $channel:path, $spawn:expr) => {{
        let (tx, mut rx) = $channel(128);
        counted!("message/ready", $runtime, OPS, {
            for n in 0..OPS {
                tx.send(n).await.unwrap();
                assert_eq!(rx.recv().await.unwrap(), n);
            }
        });
        let (tx, mut echo) = $channel(1);
        let (back, mut rx) = $channel(1);
        let task = $spawn(async move {
            // As many as the other task sends, with its warm-up.
            for _ in 0..(1 + REPEATS) * OPS / 2 {
                let n: usize = echo.recv().await.unwrap();
                back.send(n).await.unwrap();
            }
        });
        counted!("message/waiting", $runtime, OPS, {
            for n in 0..OPS / 2 {
                tx.send(n).await.unwrap();
                assert_eq!(rx.recv().await.unwrap(), n);
            }
        });
        drop(task);
    }};
}

fn channels() {
    let executor = ritsu::LocalExecutor::new();
    executor.run_until(async {
        messages!("ritsu", ritsu::channel::mpsc::bounded, |job| {
            executor.spawn_local(job)
        });
    });
    tokio::task::LocalSet::new().block_on(&tokio_local(), async {
        messages!(
            "tokio",
            tokio::sync::mpsc::channel,
            tokio::task::spawn_local
        );
    });
    let executor = smol::LocalExecutor::new();
    smol::block_on(executor.run(async {
        // Its receiver is not mutable, the others need it.
        #[allow(unused_mut)]
        {
            messages!("smol", smol::channel::bounded, |job| executor.spawn(job));
        }
    }));
}

fn live(region: &Region<System>) -> isize {
    let stats = region.change();
    stats.bytes_allocated as isize - stats.bytes_deallocated as isize
}

/// Bytes per task once a million of them have been polled and wait. Tasks start
/// in small groups, so the queues of the runtime do not grow with a backlog.
fn sleepers(metric: &str, name: &str, start: impl Fn(Arc<AtomicUsize>), drive: impl Fn()) {
    let polled = Arc::new(AtomicUsize::new(0));
    let region = Region::new(GLOBAL);
    let deadline = Instant::now() + Duration::from_secs(300);
    for started in (IN_FLIGHT..=MILLION).step_by(IN_FLIGHT) {
        for _ in 0..IN_FLIGHT {
            start(polled.clone());
        }
        while polled.load(Ordering::Acquire) < started {
            assert!(Instant::now() < deadline, "tasks did not start");
            drive();
        }
    }
    let each = live(&region) as f64 / MILLION as f64;
    row(&format!("sleeping_task/{metric}/bytes"), name, each);
}

/// A trivial task. It holds one pointer to report its first poll.
async fn waits(polled: Arc<AtomicUsize>) {
    polled.fetch_add(1, Ordering::Release);
    pending().await
}

/// The same with a timer that is far away. It is made here, because a future
/// passed as an argument would be stored twice.
async fn sleeps<F: Future>(polled: Arc<AtomicUsize>, sleep: impl FnOnce() -> F) {
    polled.fetch_add(1, Ordering::Release);
    sleep().await;
}

fn memory(which: &str) {
    let nap = thread::yield_now;
    match which {
        "ritsu" => {
            let workers = runtime(2 * MILLION);
            let start = |polled| workers.spawn(waits(polled)).ok().unwrap().detach();
            sleepers("worker/trivial", "ritsu", start, nap);
            let start = |polled| {
                let job = sleeps(polled, || ritsu::time::sleep(HOUR));
                workers.spawn(job).ok().unwrap().detach();
            };
            sleepers("worker/timer", "ritsu", start, nap);
        }
        "ritsu-local" => {
            let executor = ritsu::LocalExecutor::new();
            let drive = || while executor.tick() {};
            let start = |polled| executor.spawn_local(waits(polled)).detach();
            sleepers("local/trivial", "ritsu", start, drive);
            let start = |polled| {
                let job = sleeps(polled, || ritsu::time::sleep(HOUR));
                executor.spawn_local(job).detach();
            };
            sleepers("local/timer", "ritsu", start, drive);
        }
        "tokio" => {
            let workers = tokio_runtime();
            let _context = workers.enter();
            let start = |polled| drop(workers.spawn(waits(polled)));
            sleepers("worker/trivial", "tokio", start, nap);
            let start = |polled| drop(workers.spawn(sleeps(polled, || tokio::time::sleep(HOUR))));
            sleepers("worker/timer", "tokio", start, nap);
        }
        "smol" => {
            let start = |polled| smol::spawn(waits(polled)).detach();
            sleepers("worker/trivial", "smol", start, nap);
            let start = |polled| smol::spawn(sleeps(polled, || smol::Timer::after(HOUR))).detach();
            sleepers("worker/timer", "smol", start, nap);
        }
        other => panic!("unknown runtime {other}"),
    }
    // Dropping two million tasks is not part of this.
    std::process::exit(0);
}

const ONE_FIELD: &str = "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
const TEN_FIELDS: &str = "GET / HTTP/1.1\r\n\
    Host: localhost\r\n\
    User-Agent: Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/140.0\r\n\
    Accept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8\r\n\
    Accept-Language: en-US,en;q=0.5\r\n\
    Accept-Encoding: gzip, deflate, br\r\n\
    Referer: http://localhost/index.html\r\n\
    Cookie: session=0123456789abcdef0123456789abcdef\r\n\
    Cache-Control: no-cache\r\n\
    Pragma: no-cache\r\n\
    DNT: 1\r\n\r\n";
const BODY: &str = "Hello from Ritsu\n";

fn exchange(socket: &mut TcpStream, request: &str) {
    socket.write_all(request.as_bytes()).unwrap();
    let mut reply = [0; 1024];
    let mut len = 0;
    while !reply[..len].ends_with(BODY.as_bytes()) {
        let n = socket.read(&mut reply[len..]).unwrap();
        assert!(n > 0, "server closed the connection");
        len += n;
    }
    assert!(reply.starts_with(b"HTTP/1.1 200"));
}

/// Wait until the process has neither allocated nor freed for a while.
fn settle() {
    let mut last = GLOBAL.stats();
    let mut quiet = 0;
    while quiet < 10 {
        thread::sleep(Duration::from_millis(50));
        let now = GLOBAL.stats();
        quiet = if now == last { quiet + 1 } else { 0 };
        last = now;
    }
}

fn http() {
    use ritsu_http::{proto::Status, serve, Exchange, Response, ServeConfig};
    const CONNECTIONS: usize = 200;
    const REQUESTS: usize = 2000;
    let workers = runtime(1024);
    let listener = ritsu::io::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
    let address = listener.local_addr().unwrap();
    let token = ritsu::sync::CancellationToken::new();
    let handler = |mut exchange: Exchange<ritsu::io::TcpStream>| async move {
        exchange.respond(Response::text(Status::OK, BODY)).await
    };
    let config = ServeConfig::default();
    let server = serve(listener, workers.spawner(), config, token, handler);
    workers.spawn(server).ok().unwrap().detach();

    let mut socket = TcpStream::connect(address).unwrap();
    for (name, request) in [("1_field", ONE_FIELD), ("10_fields", TEN_FIELDS)] {
        counted!(&format!("http_request/{name}"), "ritsu", REQUESTS, {
            for _ in 0..REQUESTS {
                exchange(&mut socket, request);
            }
            settle();
        });
    }
    let mut sockets = Vec::with_capacity(2 * CONNECTIONS);
    // The warm-up grows the tables of the runtime. Later ones reuse its places.
    counted!("http_connection/open", "ritsu", CONNECTIONS, {
        sockets.clear();
        settle();
        for _ in 0..CONNECTIONS {
            sockets.push(TcpStream::connect(address).unwrap());
        }
        settle();
    });
    let [new, used] = idle(&mut sockets, CONNECTIONS, || {
        TcpStream::connect(address).unwrap()
    });
    row("http_connection/idle_new/bytes", "ritsu", new);
    row("http_connection/idle_used/bytes", "ritsu", used);
}

/// Live bytes for each of `count` more connections, before and after a request.
/// The lowest of the repetitions, which reuse the places of the first.
fn idle(sockets: &mut Vec<TcpStream>, count: usize, open: impl Fn() -> TcpStream) -> [f64; 2] {
    let kept = sockets.len();
    let mut lowest = [f64::INFINITY; 2];
    for repeat in 0..=REPEATS {
        sockets.truncate(kept);
        settle();
        let region = Region::new(GLOBAL);
        sockets.extend((0..count).map(|_| open()));
        settle();
        let new = live(&region) as f64 / count as f64;
        for socket in &mut sockets[kept..] {
            exchange(socket, TEN_FIELDS);
        }
        settle();
        let used = live(&region) as f64 / count as f64;
        if repeat > 0 {
            lowest = [lowest[0].min(new), lowest[1].min(used)];
        }
    }
    lowest
}

/// An echo server that receives masked binary messages.
fn websocket() {
    use ritsu_ws::{accept, handshake::ServerOptions, Config};
    const CONNECTIONS: usize = 200;
    const MESSAGES: usize = 2000;
    const HANDSHAKE: &str = "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
        Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\
        Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    let workers = runtime(1024);
    let listener = ritsu::io::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
    let address = listener.local_addr().unwrap();
    let spawner = workers.spawner();
    let serve = async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let echo = async move {
                let options = ServerOptions::default();
                let mut socket = accept(stream, &options, Config::default()).await.unwrap();
                while let Ok(Some(message)) = socket.recv().await {
                    socket.send(&message).await.unwrap();
                }
            };
            spawner.spawn(echo).ok().unwrap().detach();
        }
    };
    workers.spawn(serve).ok().unwrap().detach();
    let open = || {
        let mut socket = TcpStream::connect(address).unwrap();
        socket.write_all(HANDSHAKE.as_bytes()).unwrap();
        let mut reply = [0; 512];
        let mut len = 0;
        while !reply[..len].ends_with(b"\r\n\r\n") {
            len += socket.read(&mut reply[len..]).unwrap();
        }
        socket
    };
    let mut socket = open();
    for (name, size) in [("100_bytes", 100_u16), ("10000_bytes", 10_000)] {
        // Final binary frame, masked with a key of zeros.
        let mut frame = vec![0x82];
        if size < 126 {
            frame.push(0x80 | size as u8);
        } else {
            frame.push(0x80 | 126);
            frame.extend(size.to_be_bytes());
        }
        frame.resize(frame.len() + 4 + usize::from(size), 0);
        let mut reply = vec![0; frame.len() - 4];
        counted!(&format!("websocket_echo/{name}"), "ritsu", MESSAGES, {
            for _ in 0..MESSAGES {
                socket.write_all(&frame).unwrap();
                socket.read_exact(&mut reply).unwrap();
            }
            settle();
        });
    }
    let mut sockets: Vec<_> = Vec::with_capacity(CONNECTIONS);
    let mut lowest = f64::INFINITY;
    for repeat in 0..=REPEATS {
        sockets.clear();
        settle();
        let region = Region::new(GLOBAL);
        sockets.extend((0..CONNECTIONS).map(|_| open()));
        settle();
        if repeat > 0 {
            lowest = lowest.min(live(&region) as f64 / CONNECTIONS as f64);
        }
    }
    row("websocket_connection/idle/bytes", "ritsu", lowest);
}

/// Sizes of futures that programs commonly hold in a task.
fn sizes() {
    fn size<F: Future>(metric: &str, runtime: &str, future: F) {
        row(
            &format!("future/{metric}/bytes"),
            runtime,
            size_of_val(&future) as f64,
        );
    }
    async fn ritsu_echo(mut socket: ritsu::io::TcpStream) {
        let mut frame = vec![0; 1024];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }
    async fn ritsu_guarded(mut socket: ritsu::io::TcpStream) {
        let mut frame = vec![0; 1024];
        while let Ok(Ok(n)) = ritsu::time::timeout(HOUR, socket.read(&mut frame)).await {
            if n == 0 || socket.write_all(&frame[..n]).await.is_err() {
                return;
            }
        }
    }
    async fn tokio_echo(mut socket: tokio::net::TcpStream) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut frame = vec![0; 1024];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }
    async fn tokio_guarded(mut socket: tokio::net::TcpStream) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut frame = vec![0; 1024];
        while let Ok(Ok(n)) = tokio::time::timeout(HOUR, socket.read(&mut frame)).await {
            if n == 0 || socket.write_all(&frame[..n]).await.is_err() {
                return;
            }
        }
    }
    async fn smol_echo(mut socket: smol::net::TcpStream) {
        use smol::io::{AsyncReadExt, AsyncWriteExt};
        let mut frame = vec![0; 1024];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }
    // A connection for each future that owns one.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    let socket = || {
        let socket = TcpStream::connect(address).unwrap();
        socket.set_nonblocking(true).unwrap();
        socket
    };
    size("sleep", "ritsu", ritsu::time::sleep(HOUR));
    size("sleep", "smol", smol::Timer::after(HOUR));
    let (tx, mut rx) = ritsu::channel::mpsc::bounded::<u64>(1);
    size("send", "ritsu", tx.send(1));
    size("recv", "ritsu", rx.recv());
    let (tx, mut rx) = tokio::sync::mpsc::channel::<u64>(1);
    size("send", "tokio", tx.send(1));
    size("recv", "tokio", rx.recv());
    let (tx, rx) = smol::channel::bounded::<u64>(1);
    size("send", "smol", tx.send(1));
    size("recv", "smol", rx.recv());
    size(
        "echo",
        "ritsu",
        ritsu_echo(ritsu::io::TcpStream::from_std(socket()).unwrap()),
    );
    size(
        "echo_timeout",
        "ritsu",
        ritsu_guarded(ritsu::io::TcpStream::from_std(socket()).unwrap()),
    );
    // Wrappers around futures of 1 KiB. Each should add only a few bytes.
    async fn large() -> u8 {
        let held = [0; 1024];
        pending::<()>().await;
        held[1]
    }
    use ritsu::future::{either, join};
    size("timeout_1k", "ritsu", ritsu::time::timeout(HOUR, large()));
    size("either_1k_1k", "ritsu", either(large(), large()));
    size("join_1k_1k", "ritsu", join(large(), large()));
    let selection = async {
        ritsu::select! { a = large() => a, b = large() => b }
    };
    size("select_1k_1k", "ritsu", selection);
    let workers = runtime(1);
    size(
        "spawn_wait_1k",
        "ritsu",
        workers.spawner().spawn_wait(large()),
    );
    size("shield_1k", "ritsu", workers.spawner().shield(large()));
    let mut stream = ritsu::io::TcpStream::from_std(socket()).unwrap();
    let token = ritsu::sync::CancellationToken::new();
    let mut frame = [0; 8];
    let limited = ritsu::time::timeout(HOUR, stream.read(&mut frame));
    size(
        "read_timeout_cancel",
        "ritsu",
        either(limited, token.cancelled()),
    );
    drop(workers);
    let workers = tokio_local();
    let _context = workers.enter();
    size("sleep", "tokio", tokio::time::sleep(HOUR));
    let stream = || tokio::net::TcpStream::from_std(socket()).unwrap();
    size("echo", "tokio", tokio_echo(stream()));
    size("echo_timeout", "tokio", tokio_guarded(stream()));
    let stream = smol::net::TcpStream::try_from(socket()).unwrap();
    size("echo", "smol", smol_echo(stream));
}

/// What the prototype of the task core can do.
#[cfg(feature = "proto")]
mod on_proto {
    use super::*;
    use ritsu_core_proto::{
        local::{spawn_local, LocalTask},
        net::TcpStream as Stream,
        runtime::Spawner,
        source::sleep,
        task::Handle,
    };

    async fn spawns(place: &'static str, spawner: Spawner) {
        spawns!(
            place,
            "proto",
            async |id: usize| spawner.spawn(async move { id }),
            async |task: Handle<usize>| task.await.unwrap()
        );
    }

    async fn echo(mut socket: Stream) {
        let mut frame = vec![0; 1024];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    pub fn counts() {
        let workers = baseline::prototype_builder(WORKERS).build().unwrap();
        let spawner = workers.spawner();
        workers.block_on(spawns("outside", spawner.clone()));
        let task = workers.spawn(spawns("worker", spawner));
        workers.block_on(task).unwrap();
        let task = workers.spawn(async {
            let (done, result) = ritsu::channel::oneshot::channel();
            spawn_local(async {
                spawns!(
                    "local",
                    "proto",
                    async |id: usize| spawn_local(async move { id }),
                    async |task: LocalTask<usize>| task.await.unwrap()
                );
                done.send(()).unwrap();
            })
            .detach();
            result.await.unwrap();
        });
        workers.block_on(task).unwrap();
        let bell = Arc::<Bell>::default();
        workers.spawn(bell.clone().listen()).detach();
        bell.wait(0);
        counted!("wake/other_thread", "proto", OPS, bell.ring(OPS));
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let future = echo(Stream::from_std(socket).unwrap());
        row("future/echo/bytes", "proto", size_of_val(&future) as f64);
        let future = sleep(HOUR);
        row("future/sleep/bytes", "proto", size_of_val(&future) as f64);
    }

    pub fn memory() {
        let nap = thread::yield_now;
        let workers = baseline::prototype_builder(WORKERS).build().unwrap();
        let start = |polled| workers.spawn(waits(polled)).detach();
        sleepers("worker/trivial", "proto", start, nap);
        let start = |polled| workers.spawn(sleeps(polled, || sleep(HOUR))).detach();
        sleepers("worker/timer", "proto", start, nap);
        std::process::exit(0);
    }
}

fn main() {
    std::env::set_var("SMOL_THREADS", WORKERS.to_string());
    let args: Vec<_> = std::env::args().skip(1).collect();
    match &args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["spawn"] => spawn_join(),
        ["wake"] => wakes(),
        ["message"] => channels(),
        ["http"] => http(),
        ["websocket"] => websocket(),
        ["size"] => sizes(),
        #[cfg(feature = "proto")]
        ["proto"] => on_proto::counts(),
        #[cfg(feature = "proto")]
        ["memory", "proto"] => on_proto::memory(),
        ["memory", which] => memory(which),
        _ => panic!("usage: spawn|wake|message|http|websocket|size|memory RUNTIME"),
    }
}
