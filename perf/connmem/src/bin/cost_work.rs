//! Matched operations for cost-map.py and a server-only echo-cost.py mode.
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use ritsu::{
    channel::mpsc,
    io::{AsyncRead, AsyncWrite, PollRead, PollWrite},
};
use ritsu_http::{proto::Status, Response, ServerConnection};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering::*},
        mpsc::sync_channel,
        Arc,
    },
    task::{Poll, Waker},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::{
    tungstenite::{protocol::Role, Message},
    WebSocketStream,
};

#[cfg(feature = "cost-gate")]
#[path = "../cost_gate.rs"]
mod gate;

#[cfg(feature = "cost-sites")]
#[path = "../body_work.rs"]
mod body_work;

const FAR: Duration = Duration::from_secs(3600);
const PAYLOAD: [u8; 64] = [42; 64];
type Proto = ritsu_core_proto::runtime::Runtime;

enum Runtime {
    Ritsu(ritsu::Runtime),
    Proto(Proto),
    Tokio(tokio::runtime::Runtime),
}
#[derive(Clone)]
enum Spawn {
    Ritsu(ritsu::runtime::Spawner),
    Proto(ritsu_core_proto::runtime::Spawner),
    Tokio(tokio::runtime::Handle),
}
impl Spawn {
    fn start(&self, job: impl Future<Output = ()> + Send + 'static) {
        match self {
            Self::Ritsu(s) => s.spawn(job).unwrap().detach(),
            Self::Proto(s) => s.spawn(job).detach(),
            Self::Tokio(s) => drop(s.spawn(job)),
        }
    }
}
impl<F: Future<Output = ()> + Send + 'static> hyper::rt::Executor<F> for Spawn {
    fn execute(&self, job: F) {
        self.start(job);
    }
}
impl Runtime {
    fn new(name: &str) -> Self {
        match name {
            "ritsu" => Self::Ritsu(
                ritsu::Runtime::builder()
                    .workers(2)
                    .capacity(128)
                    .thread_name("cost-worker")
                    .build()
                    .unwrap(),
            ),
            "proto-lazy" | "proto-lazy-adaptive" | "proto-lazy-shards" => {
                let builder = ritsu_core_proto::runtime::Builder::new(2).thread_name("cost-worker");
                let builder = match name {
                    "proto-lazy" => builder.watch(Some(Duration::from_millis(
                        std::env::var("COST_PATROL_MS").map_or(1, |value| value.parse().unwrap()),
                    ))),
                    #[cfg(feature = "echo-cost")]
                    "proto-lazy-adaptive" => builder,
                    #[cfg(feature = "echo-cost")]
                    "proto-lazy-shards" => builder.own_event_queues(),
                    _ => panic!("{name} needs the echo-cost feature"),
                };
                Self::Proto(builder.build().unwrap())
            }
            "tokio" => Self::Tokio(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("cost-worker")
                    .enable_all()
                    .build()
                    .unwrap(),
            ),
            _ => panic!("unknown runtime {name}"),
        }
    }

    fn spawn(&self) -> Spawn {
        match self {
            Self::Ritsu(rt) => Spawn::Ritsu(rt.spawner()),
            Self::Proto(rt) => Spawn::Proto(rt.spawner()),
            Self::Tokio(rt) => Spawn::Tokio(rt.handle().clone()),
        }
    }

    fn block_on<T>(&self, job: impl Future<Output = T>) -> T {
        match self {
            Self::Ritsu(rt) => rt.block_on(job),
            Self::Proto(rt) => rt.block_on(job),
            Self::Tokio(rt) => rt.block_on(job),
        }
    }

    #[inline(never)]
    async fn spawn_join(&self, n: usize) {
        for i in 0..n {
            let job = async move { std::hint::black_box(i) };
            let result = match self {
                Self::Ritsu(rt) => rt.spawn(job).unwrap().await.unwrap(),
                Self::Proto(rt) => rt.spawn(job).await.unwrap(),
                Self::Tokio(rt) => rt.spawn(job).await.unwrap(),
            };
            assert_eq!(result, i);
        }
    }
}

#[inline(never)]
async fn channel_turn(rt: &Runtime, n: usize) {
    if matches!(rt, Runtime::Tokio(_)) {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        for i in 0..n {
            tx.send(i).await.unwrap();
            assert_eq!(rx.recv().await, Some(i));
        }
    } else {
        // Both Ritsu configurations use the same runtime-independent channel.
        let (tx, mut rx) = mpsc::bounded(8);
        for i in 0..n {
            tx.send(i).await.unwrap();
            assert_eq!(rx.recv().await.unwrap(), i);
        }
    }
}

async fn cancel_after_first_poll(timer: impl Future) {
    let mut timer = std::pin::pin!(timer);
    poll_fn(|cx| {
        assert!(timer.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
}

#[inline(never)]
async fn timer_cancel(rt: &Runtime, n: usize) {
    for _ in 0..n {
        match rt {
            Runtime::Ritsu(_) => cancel_after_first_poll(ritsu::time::Timer::after(FAR)).await,
            Runtime::Proto(_) => {
                cancel_after_first_poll(ritsu_core_proto::source::sleep(FAR)).await
            }
            Runtime::Tokio(_) => cancel_after_first_poll(tokio::time::sleep(FAR)).await,
        }
    }
}

#[test]
fn prototype_spawn_and_foreign_wake_complete() {
    let rt = Runtime::new("proto-lazy");
    rt.block_on(rt.spawn_join(16));
    external_wake(&rt, 16);
}

#[inline(never)]
fn external_wake(rt: &Runtime, n: usize) {
    let (send, recv) = sync_channel::<Waker>(0);
    let done = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        let wake_done = done.clone();
        scope.spawn(move || {
            for _ in 0..n {
                let waker = recv.recv().unwrap();
                done.store(true, Release);
                waker.wake();
            }
        });
        let (finished, wait) = sync_channel(0);
        rt.spawn().start(async move {
            for _ in 0..n {
                wake_done.store(false, Relaxed);
                let mut send = Some(&send);
                poll_fn(|cx| {
                    if let Some(send) = send.take() {
                        send.send(cx.waker().clone()).unwrap();
                        return Poll::Pending;
                    }
                    if wake_done.load(Acquire) {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
            }
            finished.send(()).unwrap();
        });
        wait.recv().unwrap();
    });
}

async fn echo<F: Future<Output = ()> + Send>(
    mut io: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    mut before_reply: impl FnMut() -> F,
) {
    let mut frame = [0; PAYLOAD.len()];
    while io.read_exact(&mut frame).await.is_ok() {
        before_reply().await;
        if io.write_all(&frame).await.is_err() {
            break;
        }
    }
}

async fn hyper_service(
    socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    spawn: Spawn,
    h2: bool,
) {
    let io = TokioIo::new(socket);
    let reply = hyper::service::service_fn(|_| async {
        Ok::<_, std::convert::Infallible>(hyper::Response::new(
            http_body_util::Empty::<bytes::Bytes>::new(),
        ))
    });
    if h2 {
        hyper::server::conn::http2::Builder::new(spawn)
            .serve_connection(io, reply)
            .await
            .unwrap();
    } else {
        hyper::server::conn::http1::Builder::new()
            .serve_connection(io, reply)
            .await
            .unwrap();
    }
}

async fn native(
    socket: impl AsyncRead + AsyncWrite + PollRead + PollWrite + Unpin + 'static,
    spawn: Spawn,
    op: &'static str,
) {
    match op {
        "echo" | "rest" | "light" => echo(ritsu_compat::Compat::new(socket), || async {}).await,
        "timer" => {
            let proto = matches!(spawn, Spawn::Proto(_));
            echo(ritsu_compat::Compat::new(socket), || async move {
                if proto {
                    cancel_after_first_poll(ritsu_core_proto::source::sleep(FAR)).await;
                } else {
                    cancel_after_first_poll(ritsu::time::Timer::after(FAR)).await;
                }
            })
            .await;
        }
        "h1" => {
            ServerConnection::new(socket, Default::default())
                .run(&|mut x| async move { x.respond(Response::new(Status::OK)).await })
                .await
                .unwrap();
        }
        #[cfg(feature = "cost-sites")]
        "h1-body" | "h1-chunked" => body_work::http(socket).await,
        "ws" => {
            let mut ws = ritsu_ws::WebSocket::new(
                socket,
                ritsu_ws::frame::Role::Server,
                Default::default(),
                vec![],
            )
            .unwrap();
            while let Ok(Some(ritsu_ws::Message::Binary(bytes))) = ws.recv().await {
                if ws.send(bytes.as_slice()).await.is_err() {
                    break;
                }
            }
        }
        // Use Hyper and the selected runtime executor for all three H2 arms.
        "h2" => hyper_service(ritsu_compat::Compat::new(socket), spawn, true).await,
        _ => unreachable!(),
    }
}

async fn reference(socket: tokio::net::TcpStream, spawn: Spawn, op: &'static str) {
    match op {
        "echo" | "rest" | "light" => echo(socket, || async {}).await,
        "timer" => {
            echo(socket, || async {
                cancel_after_first_poll(tokio::time::sleep(FAR)).await
            })
            .await
        }
        "ws" => {
            let mut ws = WebSocketStream::from_raw_socket(socket, Role::Server, None).await;
            while let Some(Ok(Message::Binary(bytes))) = ws.next().await {
                if ws.send(Message::Binary(bytes)).await.is_err() {
                    break;
                }
            }
        }
        "h1" | "h2" => hyper_service(socket, spawn, op == "h2").await,
        _ => unreachable!(),
    }
}

fn connect(address: std::net::SocketAddr) -> TcpStream {
    let peer = TcpStream::connect(address).unwrap();
    peer.set_nodelay(true).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    peer.set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    peer
}

fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = connect(listener.local_addr().unwrap());
    let (socket, _) = listener.accept().unwrap();
    socket.set_nodelay(true).unwrap();
    socket.set_nonblocking(true).unwrap();
    (peer, socket)
}

fn setup(rt: &Runtime, op: &'static str) -> TcpStream {
    let (mut peer, socket) = pair();
    let spawn = rt.spawn();
    let service = spawn.clone();
    match rt {
        Runtime::Ritsu(_) => spawn.start(async move {
            native(ritsu::io::TcpStream::from_std(socket).unwrap(), service, op).await
        }),
        Runtime::Proto(_) => spawn.start(async move {
            native(
                ritsu_core_proto::net::TcpStream::from_std(socket).unwrap(),
                service,
                op,
            )
            .await
        }),
        Runtime::Tokio(_) => spawn.start(async move {
            reference(
                tokio::net::TcpStream::from_std(socket).unwrap(),
                service,
                op,
            )
            .await
        }),
    }
    if op == "h2" {
        h2_start(&mut peer);
    }
    peer
}

fn serve(rt: &Runtime, listener: &TcpListener, op: &'static str) -> std::sync::mpsc::Receiver<()> {
    let (socket, _) = listener.accept().unwrap();
    socket.set_nodelay(true).unwrap();
    socket.set_nonblocking(true).unwrap();
    let spawn = rt.spawn();
    let service = spawn.clone();
    let (done, wait) = sync_channel(1);
    spawn.start(async move {
        match &service {
            Spawn::Ritsu(_) => {
                native(ritsu::io::TcpStream::from_std(socket).unwrap(), service, op).await
            }
            Spawn::Proto(_) => {
                native(
                    ritsu_core_proto::net::TcpStream::from_std(socket).unwrap(),
                    service,
                    op,
                )
                .await
            }
            Spawn::Tokio(_) => {
                reference(
                    tokio::net::TcpStream::from_std(socket).unwrap(),
                    service,
                    op,
                )
                .await
            }
        }
        let _ = done.send(());
    });
    wait
}

fn h2_start(peer: &mut TcpStream) {
    peer.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
        .unwrap();
    let mut payload = [0; 16384];
    let mut settings = false;
    let mut ack = false;
    while !(settings && ack) {
        let (kind, flags, _, _) = h2_frame(peer, &mut payload);
        if kind == 4 && flags == 0 {
            peer.write_all(b"\0\0\0\x04\x01\0\0\0\0").unwrap();
            settings = true;
        } else if kind == 4 && flags == 1 {
            ack = true;
        }
    }
}

fn h2_frame(peer: &mut TcpStream, payload: &mut [u8; 16384]) -> (u8, u8, u32, usize) {
    let mut head = [0; 9];
    peer.read_exact(&mut head).unwrap();
    let length = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
    peer.read_exact(&mut payload[..length]).unwrap();
    assert!(!matches!(head[3], 3 | 7), "unexpected reset or goaway");
    if head[3] == 1 {
        assert!(length > 0);
        assert_eq!(payload[0], 0x88, "expected indexed :status 200");
    }
    (
        head[3],
        head[4],
        u32::from_be_bytes(head[5..].try_into().unwrap()),
        length,
    )
}

#[inline(never)]
fn exchange(peer: &mut TcpStream, op: &str, i: usize) {
    match op {
        "echo" => {
            peer.write_all(&PAYLOAD).unwrap();
            check_echo(peer);
        }
        "h1" => {
            peer.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            // Buffered reads may fill beyond one header; there is just one empty response in flight.
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(peer);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("HTTP/1.1 200"));
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
        }
        "ws" => {
            peer.write_all(b"\x82\x84\x01\x02\x03\x04\x2b\x28\x29\x2e")
                .unwrap();
            let mut reply = [0; 6];
            peer.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, b"\x82\x04****");
        }
        "h2" => {
            let id = u32::try_from(i * 2 + 1).unwrap();
            let mut request = *b"\0\0\x0e\x01\x05\0\0\0\0\x82\x86\x84\x01\x09localhost";
            request[5..9].copy_from_slice(&id.to_be_bytes());
            peer.write_all(&request).unwrap();
            let mut head = false;
            let mut payload = [0; 16384];
            loop {
                let (kind, flags, stream, _) = h2_frame(peer, &mut payload);
                if stream == id {
                    head |= kind == 1;
                    if matches!(kind, 0 | 1) && flags & 1 != 0 {
                        assert!(head);
                        break;
                    }
                }
            }
        }
        _ => unreachable!(),
    }
}

fn check_echo(peer: &mut TcpStream) {
    let mut reply = [0; PAYLOAD.len()];
    peer.read_exact(&mut reply).unwrap();
    assert_eq!(reply, PAYLOAD);
}

fn burst(peers: &mut [TcpStream]) {
    for peer in &mut *peers {
        peer.write_all(&PAYLOAD).unwrap();
    }
    for peer in peers {
        check_echo(peer);
    }
}

#[cfg(feature = "cost-counts")]
#[allow(dead_code)]
#[path = "../../../../crates/scopebudget/src/process.rs"]
mod meter;

#[cfg(feature = "cost-counts")]
mod counts {
    use super::meter::{Counts, Process};
    use std::{collections::BTreeMap, fs, io, path::Path};

    #[global_allocator]
    static ALLOC: Process = Process;

    pub fn heap() -> Counts {
        Process::snapshot()
    }

    fn thread_snapshot(path: &Path) -> io::Result<Option<(String, u64)>> {
        let read = |file| fs::read_to_string(path.join(file));
        let sample = read("comm").and_then(|name| read("schedstat").map(|sched| (name, sched)));
        let (name, sched) = match sample {
            Ok(pair) => pair,
            // A joined helper can still disappear between readdir and these reads.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let slices = sched.split_whitespace().nth(2).and_then(|n| n.parse().ok());
        let slices =
            slices.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "schedstat slices"))?;
        Ok(Some((name.trim().to_owned(), slices)))
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_disappearing_thread_leaves_no_sample() {
        assert_eq!(
            thread_snapshot(Path::new("/proc/self/task/0")).unwrap(),
            None
        );
    }

    fn events() -> BTreeMap<String, u64> {
        let mut rows = BTreeMap::new();
        if cfg!(target_os = "linux") {
            for entry in fs::read_dir("/proc/self/task").unwrap() {
                if let Some((name, slices)) = thread_snapshot(&entry.unwrap().path()).unwrap() {
                    *rows.entry(format!("activations/{name}")).or_default() += slices;
                }
            }
        }
        rows.extend(
            ritsu_core_proto::metrics::counts()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v)),
        );
        rows
    }

    pub struct Snapshot {
        events: BTreeMap<String, u64>,
        heap: Counts,
    }
    pub fn snapshot() -> Snapshot {
        Snapshot {
            events: events(),
            heap: heap(),
        }
    }
    pub fn print(before: Snapshot) {
        let after = heap();
        let events = events();
        println!(
            "count,allocations,{}",
            after.allocations - before.heap.allocations
        );
        println!(
            "count,reallocations,{}",
            after.reallocations - before.heap.reallocations
        );
        for (k, after) in events {
            let delta = after.saturating_sub(*before.events.get(&k).unwrap_or(&0));
            println!("count,{k},{delta}");
        }
    }
}

#[cfg(all(target_arch = "aarch64", target_os = "linux"))]
#[path = "../../../lse-probe.rs"]
mod lse_probe;

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if let [_, flag, core, op] = &args[..] {
        if flag == "--server" {
            let op = ["echo", "ws", "timer"]
                .into_iter()
                .find(|x| x == op)
                .unwrap();
            let rt = Runtime::new(core);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            println!(
                "listen,{},{}",
                std::process::id(),
                listener.local_addr().unwrap().port()
            );
            serve(&rt, &listener, op).recv().unwrap();
            return;
        }
    }
    #[cfg(all(target_arch = "aarch64", target_os = "linux"))]
    if args.get(1).is_some_and(|arg| arg == "--lse-receipt") {
        lse_probe::run();
        return;
    }
    let [_, core, op, n] = &args[..] else {
        panic!("usage: cost-work CORE OP N | --server CORE OP")
    };
    let n: usize = n.parse().unwrap();
    assert!(n > 0);
    #[cfg(feature = "cost-gate")]
    if let Some(name) = op.strip_prefix("gate-") {
        gate::run(core, name, n);
        println!("ok,{core},{op},{n}");
        return;
    }
    let rt = Runtime::new(core);
    let setup_peers = |op, size| (0..size).map(|_| setup(&rt, op)).collect::<Vec<_>>();
    match op.as_str() {
        "host" => {
            const HOSTS: [(&[u8], bool); 6] = [
                (b"localhost", true),
                (b"example.test:443", true),
                (b"[::1]:1", true),
                (b"example.test:", true),
                (b"example.test:4:3", false),
                (b"[::1]suffix", false),
            ];
            #[cfg(feature = "cost-counts")]
            let before = counts::snapshot();
            for i in 0..n {
                let (host, valid) = HOSTS[i % HOSTS.len()];
                assert_eq!(
                    ritsu_http_proto::valid_host(std::hint::black_box(host)),
                    valid
                );
            }
            #[cfg(feature = "cost-counts")]
            counts::print(before);
        }
        "spawn" | "wake" | "channel" | "timer" => {
            #[cfg(feature = "cost-counts")]
            let before = counts::snapshot();
            match op.as_str() {
                "spawn" => rt.block_on(rt.spawn_join(n)),
                "wake" => external_wake(&rt, n),
                "channel" => rt.block_on(channel_turn(&rt, n)),
                "timer" => rt.block_on(timer_cancel(&rt, n)),
                _ => unreachable!(),
            }
            #[cfg(feature = "cost-counts")]
            counts::print(before);
        }
        "burst" | "rest" | "light" => {
            let mut peers = if op == "light" {
                setup_peers("light", 1)
            } else {
                setup_peers("rest", 8)
            };
            let pause = || {
                if op != "burst" {
                    std::thread::sleep(Duration::from_millis(100));
                }
            };
            burst(&mut peers);
            pause();
            #[cfg(feature = "cost-counts")]
            let before = counts::snapshot();
            for _ in 0..n {
                burst(&mut peers);
                pause();
            }
            #[cfg(feature = "cost-counts")]
            counts::print(before);
        }
        #[cfg(feature = "cost-sites")]
        op @ ("h1-body" | "h1-chunked" | "h2-native" | "tls" | "ws-body") => {
            body_work::run(&rt, op, n)
        }
        op => {
            let op = ["echo", "h1", "ws", "h2"]
                .into_iter()
                .find(|&x| x == op)
                .expect("unknown operation");
            let mut peer = setup(&rt, op);
            exchange(&mut peer, op, 0);
            #[cfg(feature = "cost-counts")]
            let before = counts::snapshot();
            for i in 1..=n {
                exchange(&mut peer, op, i);
            }
            #[cfg(feature = "cost-counts")]
            counts::print(before);
        }
    }
    println!("ok,{core},{op},{n}");
}
