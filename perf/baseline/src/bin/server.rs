//! TCP echo server of perf/baseline.py. The load comes from defaults_client,
//! the same for every runtime.
//!
//!     server RUNTIME WORKERS PAYLOAD plain|one|busy|block|spikeN
//!
//! Prints `listening ADDRESS`. On stdin, `noise` starts the background task of
//! the mode and `quit` exits. The first byte of a reply is the worker that
//! owns the connection. Only Ritsu can choose it, the others answer 0.
//!
//! one: Ritsu puts every connection on worker 0. The others have no such
//! choice and spread them as always.
//! busy: one task computes for 100 µs and yields, forever.
//! block: one task blocks its thread for 50 ms, then sleeps for 50 ms.
//! spikeN: about one request in N computes for 1 to 5 ms, at irregular times.
//!
//! BASELINE_NOISY sets how many of these background tasks start, one by default.
#![deny(unsafe_code)]
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[allow(
    unsafe_code,
    reason = "The receipt exports three debugger marker symbols."
)]
#[path = "../../../lse-probe.rs"]
mod lse_probe;
use std::{
    io::{BufRead, Write},
    net::SocketAddr,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

#[cfg(all(target_os = "linux", feature = "quota-trace"))]
#[path = "server/quota_trace.rs"]
mod quota_trace;

const SLICE: Duration = Duration::from_micros(100);
const BLOCK: Duration = Duration::from_millis(50);

fn any_port() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

fn listening(address: SocketAddr) {
    println!("listening {address}");
    std::io::stdout().flush().unwrap();
}

fn busy_slice() -> Duration {
    std::env::var("BASELINE_BUSY_US").map_or(SLICE, |value| {
        let micros = value.parse().unwrap();
        assert!(micros > 0);
        Duration::from_micros(micros)
    })
}

fn compute(slice: Duration) {
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    quota_trace::compute(b'B');
    let start = Instant::now();
    while start.elapsed() < slice {
        std::hint::spin_loop();
    }
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    quota_trace::compute(b'E');
}

/// One request in this many is long. Zero for none.
static SPIKES: AtomicU64 = AtomicU64::new(0);

/// The work of a request. Which ones are long follows from their number alone, so it is
/// irregular, and the same for every runtime.
fn answer() {
    let every = SPIKES.load(Relaxed);
    if every == 0 {
        return;
    }
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    // splitmix64
    let mut word = NUMBER
        .fetch_add(1, Relaxed)
        .wrapping_add(1)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    word = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    word = (word ^ (word >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    word ^= word >> 31;
    if word.is_multiple_of(every) {
        let long = Duration::from_micros(1000 + (word >> 32) % 4000);
        compute(long);
    }
}

/// Obey the driver. The main thread does nothing else.
fn commands(mut noise: impl FnMut()) {
    for line in std::io::stdin().lock().lines() {
        match line.unwrap().as_str() {
            "noise" => {
                let count = std::env::var("BASELINE_NOISY").ok();
                for _ in 0..count.map_or(1, |text| text.parse().unwrap()) {
                    noise();
                }
            }
            #[cfg(feature = "proto-counters")]
            "counts" => {
                for (name, value) in ritsu_core_proto::runtime::counts() {
                    println!("count {name} {value}");
                }
                println!("counted");
            }
            #[cfg(all(
                target_os = "linux",
                feature = "quota-trace",
                feature = "proto-counters"
            ))]
            "worker-counts" => {
                for (worker, counts) in ritsu_core_proto::metrics::workers() {
                    for (name, value) in counts {
                        println!("worker-count {worker} {name} {value}");
                    }
                }
                println!("counted");
            }
            "quit" => break,
            other => panic!("unknown command {other}"),
        }
    }
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    quota_trace::flush();
    // Shutdown is not part of this comparison.
    std::process::exit(0);
}

mod on_ritsu {
    use super::*;
    use ritsu::{
        coop::yield_now,
        io::{TcpListener, TcpStream},
        runtime::Spawner,
        time::sleep,
        Runtime,
    };

    async fn echo(mut socket: TcpStream, owner: usize, payload: usize) {
        let mut frame = vec![0; payload];
        #[cfg(all(target_os = "linux", feature = "quota-trace"))]
        let mut trace = quota_trace::Socket::new(|| socket.peer_addr());
        loop {
            let read = socket.read_exact(&mut frame);
            #[cfg(all(target_os = "linux", feature = "quota-trace"))]
            let read = trace.read(read);
            if read.await.is_err() {
                return;
            }
            #[cfg(all(target_os = "linux", feature = "quota-trace"))]
            trace.complete(&frame);
            answer();
            frame[0] = owner as u8;
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    /// Connections go to the workers in turn, as with a plain spawn. Naming
    /// the worker only lets the reply report it.
    async fn accept(spawner: Spawner, workers: usize, payload: usize) {
        let listener = TcpListener::bind(any_port()).unwrap();
        listening(listener.local_addr().unwrap());
        for owner in (0..workers).cycle() {
            let (socket, _) = listener.accept().await.unwrap();
            socket.set_nodelay(true).unwrap();
            let task = spawner.spawn_on(owner, echo(socket, owner, payload));
            task.ok().unwrap().detach();
        }
    }

    pub fn run(workers: usize, payload: usize, mode: &str) {
        let runtime = Runtime::new(workers, 8192).unwrap();
        let spawner = runtime.spawner();
        let owners = if mode == "one" { 1 } else { workers };
        let job = accept(spawner.clone(), owners, payload);
        spawner.spawn_on(0, job).ok().unwrap().detach();
        commands(|| match mode {
            "busy" => {
                let job = async {
                    let slice = busy_slice();
                    loop {
                        compute(slice);
                        yield_now().await;
                    }
                };
                spawner.spawn_on(0, job).ok().unwrap().detach();
            }
            "block" => {
                let job = async {
                    loop {
                        thread::sleep(BLOCK);
                        sleep(BLOCK).await;
                    }
                };
                spawner.spawn_on(0, job).ok().unwrap().detach();
            }
            _ => {}
        });
    }
}

mod on_tokio {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        runtime::Builder,
        task::yield_now,
        time::sleep,
    };

    async fn echo(mut socket: TcpStream, payload: usize) {
        let mut frame = vec![0; payload];
        #[cfg(all(target_os = "linux", feature = "quota-trace"))]
        let mut trace = quota_trace::Socket::new(|| socket.peer_addr());
        loop {
            let read = socket.read_exact(&mut frame);
            #[cfg(all(target_os = "linux", feature = "quota-trace"))]
            let read = trace.read(read);
            if read.await.is_err() {
                return;
            }
            #[cfg(all(target_os = "linux", feature = "quota-trace"))]
            trace.complete(&frame);
            answer();
            frame[0] = 0;
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    async fn accept(payload: usize) {
        let listener = TcpListener::bind(any_port()).await.unwrap();
        listening(listener.local_addr().unwrap());
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            socket.set_nodelay(true).unwrap();
            tokio::spawn(echo(socket, payload));
        }
    }

    pub fn run(workers: usize, payload: usize, mode: &str) {
        let mut builder = Builder::new_multi_thread();
        builder.worker_threads(workers).enable_all();
        #[cfg(all(feature = "quota-trace", tokio_unstable))]
        {
            if let Ok(ticks) = std::env::var("BASELINE_TOKIO_EVENT_INTERVAL") {
                builder.event_interval(ticks.parse().unwrap());
            }
            if std::env::var_os("BASELINE_TOKIO_NO_LIFO").is_some() {
                builder.disable_lifo_slot();
            }
        }
        let runtime = builder.build().unwrap();
        runtime.spawn(accept(payload));
        commands(|| match mode {
            "busy" => drop(runtime.spawn(async {
                let slice = busy_slice();
                loop {
                    compute(slice);
                    yield_now().await;
                }
            })),
            "block" => drop(runtime.spawn(async {
                loop {
                    thread::sleep(BLOCK);
                    sleep(BLOCK).await;
                }
            })),
            _ => {}
        });
    }
}

mod on_smol {
    use super::*;
    use smol::{
        future::yield_now,
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        Timer,
    };

    async fn echo(mut socket: TcpStream, payload: usize) {
        let mut frame = vec![0; payload];
        while socket.read_exact(&mut frame).await.is_ok() {
            answer();
            frame[0] = 0;
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    async fn accept(payload: usize) {
        let listener = TcpListener::bind(any_port()).await.unwrap();
        listening(listener.local_addr().unwrap());
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            socket.set_nodelay(true).unwrap();
            smol::spawn(echo(socket, payload)).detach();
        }
    }

    pub fn run(workers: usize, payload: usize, mode: &str) {
        std::env::set_var("SMOL_THREADS", workers.to_string());
        smol::spawn(accept(payload)).detach();
        commands(|| match mode {
            "busy" => smol::spawn(async {
                let slice = busy_slice();
                loop {
                    compute(slice);
                    yield_now().await;
                }
            })
            .detach(),
            "block" => smol::spawn(async {
                loop {
                    thread::sleep(BLOCK);
                    Timer::after(BLOCK).await;
                }
            })
            .detach(),
            _ => {}
        });
    }
}

#[cfg(feature = "proto")]
mod on_proto {
    use super::*;
    use ritsu::coop::yield_now;
    use ritsu_core_proto::{
        net::{TcpListener, TcpStream},
        runtime::{Spawner, Spread},
        source::sleep,
    };

    async fn echo(mut socket: TcpStream, payload: usize) {
        let mut frame = vec![0; payload];
        #[cfg(all(target_os = "linux", feature = "quota-trace"))]
        let mut trace = quota_trace::Socket::new(|| socket.peer_addr());
        loop {
            let read = socket.read_exact(&mut frame);
            #[cfg(all(target_os = "linux", feature = "quota-trace"))]
            let read = trace.read(read);
            if read.await.is_err() {
                return;
            }
            #[cfg(all(target_os = "linux", feature = "quota-trace"))]
            trace.complete(&frame);
            answer();
            frame[0] = 0;
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    async fn accept(payload: usize) {
        let listener = TcpListener::bind(any_port()).unwrap();
        listening(listener.local_addr().unwrap());
        let spawner = Spawner::current().unwrap();
        loop {
            let socket = listener.accept().await.unwrap();
            socket.set_nodelay(true).unwrap();
            spawner.spawn(echo(socket, payload)).detach();
        }
    }

    pub fn run(workers: usize, payload: usize, mode: &str) {
        #[cfg(feature = "proto-runtime-debug")]
        ritsu_core_proto::debug::start();
        let every = std::env::var("PROTO_WATCH_US").ok();
        let every = every.map_or(1000, |text| text.parse().unwrap());
        let every = Some(Duration::from_micros(every));
        let size = |name, default| {
            let text = std::env::var(name).ok();
            text.map_or(default, |text| text.parse().unwrap())
        };
        let builder = baseline::prototype_builder(workers);
        let runtime = builder
            .watch(every)
            .sizes(size("PROTO_HAUL", 32), size("PROTO_BATCH", 128))
            .level(size("PROTO_LEVEL", 1) == 1)
            .spread(
                [
                    Spread::Own,
                    Spread::Shortest,
                    Spread::Home,
                    Spread::Stay,
                    Spread::Surplus,
                ][size("PROTO_SPREAD", 0)],
            )
            .build()
            .unwrap();
        runtime.spawn(accept(payload)).detach();
        commands(|| match mode {
            "busy" => runtime
                .spawn(async {
                    let slice = busy_slice();
                    loop {
                        compute(slice);
                        yield_now().await;
                    }
                })
                .detach(),
            "block" => runtime
                .spawn(async {
                    loop {
                        thread::sleep(BLOCK);
                        sleep(BLOCK).await;
                    }
                })
                .detach(),
            _ => {}
        });
    }
}

fn main() {
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    if std::env::args().nth(1).as_deref() == Some("--lse-receipt") {
        lse_probe::run();
        return;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [runtime, workers, payload, mode] = &args[..] else {
        panic!("usage: server RUNTIME WORKERS PAYLOAD plain|one|busy|block|spikeN");
    };
    if let Some(every) = mode.strip_prefix("spike") {
        SPIKES.store(every.parse().unwrap(), Relaxed);
    } else {
        assert!(["plain", "one", "busy", "block"].contains(&mode.as_str()));
    }
    let (workers, payload) = (workers.parse().unwrap(), payload.parse().unwrap());
    match runtime.as_str() {
        "ritsu" => on_ritsu::run(workers, payload, mode),
        "tokio" => on_tokio::run(workers, payload, mode),
        "smol" => on_smol::run(workers, payload, mode),
        #[cfg(feature = "proto")]
        "proto" => on_proto::run(workers, payload, mode),
        _ => panic!("unknown runtime {runtime}"),
    }
}
