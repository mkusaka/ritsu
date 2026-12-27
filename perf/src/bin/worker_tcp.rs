//! Eight-byte loopback ping-pong with fixed endpoints and reactor controls.
#![forbid(unsafe_code)]
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{
    io::{IoDriver, Listener, Stream},
    runtime::ExperimentalBackend as Backend,
};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, io, net::SocketAddr, thread, time::Instant};
use tokio::{
    net::{TcpListener, TcpStream},
    runtime::Builder,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 4096;
const WARM: usize = 256;

enum Socket {
    Native(Stream),
    Tokio(TcpStream),
}

impl Socket {
    async fn exchange(&mut self, frame: &mut [u8; 8], write: bool) {
        match self {
            Self::Native(s) => {
                if write {
                    s.write_all(frame).await.unwrap()
                } else {
                    s.read_exact(frame).await.unwrap()
                }
            }
            Self::Tokio(s) => {
                let mut offset = 0;
                while offset < frame.len() {
                    let result = if write {
                        s.writable().await.unwrap();
                        s.try_write(&frame[offset..])
                    } else {
                        s.readable().await.unwrap();
                        s.try_read(&mut frame[offset..])
                    };
                    match result {
                        Ok(0) => panic!("short frame"),
                        Ok(n) => offset += n,
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                            ) =>
                        {
                            continue
                        }
                        Err(e) => panic!("{e}"),
                    }
                }
            }
        }
    }
}
enum Server {
    Native(Listener),
    Tokio(TcpListener),
}
async fn echo(listener: Server) {
    let socket = match listener {
        Server::Native(l) => {
            let s = l.accept().await.unwrap().0;
            s.set_nodelay(true).unwrap();
            Socket::Native(s)
        }
        Server::Tokio(l) => {
            let s = l.accept().await.unwrap().0;
            s.set_nodelay(true).unwrap();
            Socket::Tokio(s)
        }
    };
    serve(socket).await;
}

async fn serve(mut socket: Socket) {
    for i in 0..N + WARM {
        let mut frame = [0; 8];
        socket.exchange(&mut frame, false).await;
        assert_eq!(frame, (i as u64).to_le_bytes());
        socket.exchange(&mut frame, true).await;
    }
}

async fn client(addr: SocketAddr, native: bool, round: usize, label: &str) {
    let socket = if native {
        let s = Stream::connect(addr).await.unwrap();
        s.set_nodelay(true).unwrap();
        Socket::Native(s)
    } else {
        let s = TcpStream::connect(addr).await.unwrap();
        s.set_nodelay(true).unwrap();
        Socket::Tokio(s)
    };
    measure(socket, round, label).await;
}

async fn measure(mut socket: Socket, round: usize, label: &str) {
    let mut samples = Vec::with_capacity(N);
    let mut region = Region::new(GLOBAL);
    for i in 0..N + WARM {
        if i == WARM {
            region.reset();
        }
        let mut frame = (i as u64).to_le_bytes();
        let start = Instant::now();
        socket.exchange(&mut frame, true).await;
        frame.fill(0);
        socket.exchange(&mut frame, false).await;
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(frame, (i as u64).to_le_bytes());
        if i >= WARM {
            samples.push(elapsed);
        }
    }
    let stats = region.change();
    samples.sort_unstable();
    println!(
        "{label},{round},{N},{},{},{},{},{}",
        samples[N / 2],
        samples[N * 99 / 100],
        samples[N * 999 / 1000],
        stats.allocations,
        stats.bytes_allocated
    );
}
// Like the fixed controls, with readiness polled by the parked workers.
fn worker(backend: Backend) -> io::Result<ritsu::Runtime> {
    ritsu::Runtime::builder()
        .workers(2)
        .capacity(8)
        .work_stealing(backend != Backend::Mutex)
        .experimental_backend(backend)
        .max_embedded_size(usize::MAX)
        .io_driver(IoDriver::Worker)
        .build()
}
fn sample(round: usize, label: &'static str) {
    let native = !label.ends_with("-tokio");
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    if label.ends_with("-dedicated") {
        let driver = Builder::new_current_thread().enable_io().build().unwrap();
        let listener = std::net::TcpListener::bind(addr).unwrap();
        let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let peer = listener.accept().unwrap().0;
        let register = |socket: std::net::TcpStream| {
            let _guard = driver.enter();
            socket.set_nonblocking(true).unwrap();
            socket.set_nodelay(true).unwrap();
            Socket::Tokio(TcpStream::from_std(socket).unwrap())
        };
        let peer = register(peer);
        let client = register(client);
        let (stop, done) = tokio::sync::oneshot::channel::<()>();
        let io = thread::spawn(move || driver.block_on(done).unwrap());
        tokio_sample(label, serve(peer), measure(client, round, label));
        stop.send(()).unwrap();
        io.join().unwrap();
        return;
    }
    let (server, addr) = if native {
        let l = Listener::bind(addr).unwrap();
        let addr = l.local_addr().unwrap();
        (Server::Native(l), addr)
    } else {
        let l = std::net::TcpListener::bind(addr).unwrap();
        l.set_nonblocking(true).unwrap();
        let addr = l.local_addr().unwrap();
        // Register inside the server's runtime below.
        return tokio_sample(
            label,
            async move { echo(Server::Tokio(TcpListener::from_std(l).unwrap())).await },
            client(addr, false, round, label),
        );
    };
    if label.starts_with("split") || label.starts_with("shared") {
        return tokio_sample(label, echo(server), client(addr, true, round, label));
    }
    let rt = match label {
        "fixed-native" => ritsu::Runtime::new(2, 8),
        "atomic-native" => backends::slots(2, 8),
        "embedded-native" => backends::embedded(2, 8),
        "fixed-worker" => worker(Backend::Mutex),
        "embedded-worker" => worker(Backend::Embedded),
        _ => unreachable!(),
    }
    .unwrap();
    // Never label a fallback sample as the worker driver.
    let polling = if label.ends_with("-worker") { 2 } else { 0 };
    assert_eq!(rt.polling_workers(), polling);
    let sp = rt.spawner();
    let server = sp.spawn_on(0, echo(server)).unwrap();
    let client = sp.spawn_on(1, client(addr, true, round, label)).unwrap();
    ritsu::LocalExecutor::new().run_until(async {
        client.await.unwrap();
        server.await.unwrap();
    });
    rt.shutdown();
}

fn tokio_sample(
    label: &'static str,
    server: impl std::future::Future<Output = ()> + Send + 'static,
    client: impl std::future::Future<Output = ()> + Send + 'static,
) {
    if label.starts_with("split") {
        let worker = || Builder::new_current_thread().enable_io().build().unwrap();
        let peer = thread::spawn(move || worker().block_on(server));
        worker().block_on(client);
        peer.join().unwrap();
    } else {
        let rt = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_io()
            .build()
            .unwrap();
        let peer = rt.spawn(server);
        let request = rt.spawn(client);
        rt.block_on(async {
            request.await.unwrap();
            peer.await.unwrap()
        });
    }
}

// Competitors and the measured socket share one endpoint executor.
fn loaded_local(
    name: &'static str,
    peers: usize,
    job: impl std::future::Future<Output = ()> + Send + 'static,
) {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let native = name != "tokio";
    let stop = Arc::new(AtomicBool::new(false));
    let competitor = || {
        let stop = stop.clone();
        async move {
            let mut turns = 0u64;
            while !stop.load(Ordering::Relaxed) {
                turns += 1;
                if native {
                    ritsu::coop::yield_now().await;
                } else {
                    tokio::task::yield_now().await;
                }
            }
            turns
        }
    };
    if native {
        let ex = if name == "worker" {
            let ex = ritsu::LocalExecutor::with_io_driver(IoDriver::Worker);
            assert!(ex.polls_io());
            ex
        } else {
            ritsu::LocalExecutor::new()
        };
        let mut others = Vec::new();
        for _ in 0..peers {
            others.push(ex.spawn_local(competitor()));
        }
        let measured = ex.spawn_local(job);
        ex.run_until(async {
            measured.await.unwrap();
            stop.store(true, Ordering::Relaxed);
            for peer in others {
                assert!(peer.await.unwrap() > 0);
            }
        });
    } else {
        let rt = Builder::new_current_thread().enable_io().build().unwrap();
        rt.block_on(async {
            let mut others = Vec::new();
            for _ in 0..peers {
                others.push(tokio::spawn(competitor()));
            }
            tokio::spawn(job).await.unwrap();
            stop.store(true, Ordering::Relaxed);
            for peer in others {
                assert!(peer.await.unwrap() > 0);
            }
        });
    }
}

fn loaded_samples() {
    let mut cases = [
        ("ritsu", 1, 1),
        ("worker", 1, 1),
        ("tokio", 1, 1),
        ("ritsu", 8, 0),
        ("worker", 8, 0),
        ("tokio", 8, 0),
        ("ritsu", 0, 8),
        ("worker", 0, 8),
        ("tokio", 0, 8),
    ];
    for round in 0..cases.len() {
        for (name, tx, rx) in cases {
            let native = name != "tokio";
            let label = format!("{name}-{tx}-{rx}");
            let addr = SocketAddr::from(([127, 0, 0, 1], 0));
            let (addr, peer) = if native {
                let l = Listener::bind(addr).unwrap();
                let addr = l.local_addr().unwrap();
                let peer = thread::spawn(move || loaded_local(name, rx, echo(Server::Native(l))));
                (addr, peer)
            } else {
                let l = std::net::TcpListener::bind(addr).unwrap();
                l.set_nonblocking(true).unwrap();
                let addr = l.local_addr().unwrap();
                let peer = thread::spawn(move || {
                    loaded_local(name, rx, async move {
                        echo(Server::Tokio(TcpListener::from_std(l).unwrap())).await;
                    })
                });
                (addr, peer)
            };
            loaded_local(name, tx, async move {
                client(addr, native, round, &label).await;
            });
            peer.join().unwrap();
        }
        cases.rotate_left(1);
    }
}

// A separate process drives batches and samples only the server's CPU time.
// Use the same child set on all three current-thread executors.
fn many(name: &'static str) {
    loaded_local(name, 0, async move {
        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        let listener = if name == "tokio" {
            Server::Tokio(TcpListener::bind(addr).await.unwrap())
        } else {
            Server::Native(Listener::bind(addr).unwrap())
        };
        let bound = match &listener {
            Server::Native(s) => s.local_addr().unwrap(),
            Server::Tokio(s) => s.local_addr().unwrap(),
        };
        println!("listening,{}", bound.port());
        let mut sockets = Vec::new();
        for _ in 0..128 {
            let socket = match &listener {
                Server::Native(l) => {
                    let s = l.accept().await.unwrap().0;
                    s.set_nodelay(true).unwrap();
                    Socket::Native(s)
                }
                Server::Tokio(l) => {
                    let s = l.accept().await.unwrap().0;
                    s.set_nodelay(true).unwrap();
                    Socket::Tokio(s)
                }
            };
            sockets.push(socket);
        }
        ritsu::future::join_all(sockets.into_iter().map(|mut socket| async move {
            let mut frame = [0; 8];
            for _ in 0..=256 {
                socket.exchange(&mut frame, false).await;
                socket.exchange(&mut frame, true).await;
            }
        }))
        .await;
    });
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--many-ritsu") => return many("ritsu"),
        Some("--many-worker") => return many("worker"),
        Some("--many-tokio") => return many("tokio"),
        _ => {}
    }
    println!("scheduler_io,round,trips,p50_ns,p99_ns,p999_ns,allocations,bytes");
    if std::env::args().nth(1).as_deref() == Some("--competing") {
        loaded_samples();
        return;
    }
    let mut labels = [
        "fixed-native",
        "split-tokio",
        "embedded-native",
        "shared-native",
        "atomic-native",
        "shared-tokio",
        "split-native",
        "shared-dedicated",
        "fixed-worker",
        "split-dedicated",
        "embedded-worker",
    ];
    for round in 0..labels.len() {
        for label in labels {
            sample(round, label);
        }
        labels.rotate_left(1);
    }
}
