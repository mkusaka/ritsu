//! Times of operations inside one process. perf/baseline.py runs each sample
//! in a new process and states what the runtimes have in common.
//!
//!     bench RUNTIME PLACE TEST WORKERS WINDOW_MS    prints ns per operation
//!     bench RUNTIME memory trivial|timer            prints resident bytes per task
//!
//! A run is repeated with more operations until it fills the window. The
//! shorter runs before it are the warm-up. All runtimes execute the same source,
//! from the macro below, with their own spawn, join, yield and channels.
#![deny(unsafe_code)]
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[allow(
    unsafe_code,
    reason = "The receipt exports three debugger marker symbols."
)]
#[path = "../../../lse-probe.rs"]
mod lse_probe;
use std::{
    future::{pending, Future},
    hint::black_box,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const HOUR: Duration = Duration::from_secs(3600);
const MILLION: usize = 1_000_000;
const PEERS: usize = 8;

/// Repeat with more operations until one run takes the whole window.
fn calibrated(window: Duration, mut run: impl FnMut(usize) -> Duration) -> f64 {
    // A fixed number of operations, for a tool that counts instructions.
    if let Ok(count) = std::env::var("BENCH_COUNT") {
        run(count.parse().unwrap());
        return 0.0;
    }
    let mut count = 1000;
    loop {
        let time = run(count);
        if time >= window {
            return time.as_nanos() as f64 / count as f64;
        }
        let wanted = count as f64 * 1.2 * window.as_secs_f64() / time.as_secs_f64().max(1e-9);
        count = (wanted as usize).clamp(2 * count, 100 * count);
    }
}

/// The tests that take a runtime by its operations. `$got` is the pattern of
/// a received value.
macro_rules! tests {
    ($spawn:expr, $join:expr, $yield:expr, $many_to_one:path, $many_to_many:path, $got:path) => {
        /// `batch` tasks at a time are spawned and then joined in order.
        pub async fn spawn_join(count: usize, batch: usize) -> Duration {
            let mut tasks = Vec::with_capacity(batch);
            let start = Instant::now();
            for _ in 0..count.div_ceil(batch) {
                for id in 0..batch {
                    tasks.push($spawn(async move { black_box(id) }));
                }
                for (id, task) in tasks.drain(..).enumerate() {
                    assert_eq!($join(task).await, id);
                }
            }
            start.elapsed()
        }

        pub async fn yields(count: usize, tasks: usize) -> Duration {
            let start = Instant::now();
            let tasks: Vec<_> = (0..tasks)
                .map(|_| {
                    $spawn(async move {
                        for _ in 0..count.div_ceil(tasks) {
                            $yield.await;
                        }
                    })
                })
                .collect();
            for task in tasks {
                $join(task).await;
            }
            start.elapsed()
        }

        /// Two tasks pass a value back and forth. One operation is a round trip.
        #[allow(unused_mut)]
        pub async fn ping_pong(count: usize) -> Duration {
            let (ping, mut pinged) = $many_to_one(1);
            let (pong, mut ponged) = $many_to_one(1);
            let start = Instant::now();
            let echo = $spawn(async move {
                while let $got(value) = pinged.recv().await {
                    let value: usize = value;
                    if pong.send(value).await.is_err() {
                        return;
                    }
                }
            });
            let first = $spawn(async move {
                for value in 0..count {
                    ping.send(value).await.unwrap();
                    let $got(back) = ponged.recv().await else {
                        panic!("closed")
                    };
                    assert_eq!(back, value);
                }
            });
            $join(first).await;
            $join(echo).await;
            start.elapsed()
        }

        #[allow(unused_mut)]
        pub async fn to_one(count: usize, senders: usize) -> Duration {
            let (tx, mut rx) = $many_to_one(128);
            let start = Instant::now();
            let each = count.div_ceil(senders);
            let sending: Vec<_> = (0..senders)
                .map(|_| {
                    let tx = tx.clone();
                    $spawn(async move {
                        for value in 0..each {
                            tx.send(value).await.unwrap();
                        }
                    })
                })
                .collect();
            drop(tx);
            let receiver = $spawn(async move {
                let mut received = 0;
                while let $got(value) = rx.recv().await {
                    black_box::<usize>(value);
                    received += 1;
                }
                received
            });
            assert_eq!($join(receiver).await, each * senders);
            for task in sending {
                $join(task).await;
            }
            start.elapsed()
        }

        pub async fn to_many(count: usize, peers: usize) -> Duration {
            let (tx, rx) = $many_to_many(128);
            let start = Instant::now();
            let each = count.div_ceil(peers);
            let sending: Vec<_> = (0..peers)
                .map(|_| {
                    let tx = tx.clone();
                    $spawn(async move {
                        for value in 0..each {
                            tx.send(value).await.unwrap();
                        }
                    })
                })
                .collect();
            drop(tx);
            let receiving: Vec<_> = (0..peers)
                .map(|_| {
                    let rx = rx.clone();
                    $spawn(async move {
                        let mut received = 0;
                        while let Ok(value) = rx.recv().await {
                            black_box::<usize>(value);
                            received += 1;
                        }
                        received
                    })
                })
                .collect();
            let mut received = 0;
            for task in receiving {
                received += $join(task).await;
            }
            assert_eq!(received, each * peers);
            for task in sending {
                $join(task).await;
            }
            start.elapsed()
        }

        /// The same small test in several tasks at once, for example one for each worker.
        /// The operations are shared out, so the time of one falls if they do not disturb
        /// each other.
        pub async fn at_once(count: usize, tasks: usize, spawning: bool) -> Duration {
            let start = Instant::now();
            let each = count.div_ceil(tasks);
            let tasks: Vec<_> = (0..tasks)
                .map(|_| {
                    $spawn(async move {
                        if spawning {
                            spawn_join(each, 1).await;
                        } else {
                            ping_pong(each).await;
                        }
                    })
                })
                .collect();
            for task in tasks {
                $join(task).await;
            }
            start.elapsed()
        }

        /// The work of a test.
        pub async fn work(test: &str, count: usize) -> Duration {
            match test {
                "lock" => super::lock(count).await,
                "spawn-1" => spawn_join(count, 1).await,
                "spawn-1000" => spawn_join(count, 1000).await,
                "yield-1" => yields(count, 1).await,
                "yield-64" => yields(count, 64).await,
                "ping-pong" => ping_pong(count).await,
                "channel-1-1" => to_one(count, 1).await,
                "channel-8-1" => to_one(count, PEERS).await,
                "channel-8-8" => to_many(count, PEERS).await,
                other => {
                    if let Some(tasks) = other.strip_prefix("spawn-each-") {
                        at_once(count, tasks.parse().unwrap(), true).await
                    } else if let Some(tasks) = other.strip_prefix("ping-pong-each-") {
                        at_once(count, tasks.parse().unwrap(), false).await
                    } else {
                        panic!("unknown test {other}")
                    }
                }
            }
        }
    };
}

/// A lock of `ritsu` that nobody else wants, for the count of its instructions.
async fn lock(count: usize) -> Duration {
    let value = ritsu::sync::Mutex::new(0);
    let start = Instant::now();
    for _ in 0..count {
        *value.lock().await += 1;
    }
    assert_eq!(*value.lock().await, count);
    start.elapsed()
}

/// Spawning on an executor of one thread, whose tasks need not be Send.
macro_rules! local_spawn_join {
    ($count:expr, $batch:expr, $spawn:expr, $join:expr) => {{
        let mut tasks = Vec::with_capacity($batch);
        let start = Instant::now();
        for _ in 0..usize::div_ceil($count, $batch) {
            for id in 0..$batch {
                tasks.push($spawn(async move { black_box(id) }));
            }
            for (id, task) in tasks.drain(..).enumerate() {
                assert_eq!($join(task).await, id);
            }
        }
        start.elapsed()
    }};
}

mod on_ritsu {
    use super::*;
    use ritsu::{
        channel::{self, mpsc},
        coop::yield_now,
        runtime::{RemoteTask, Spawner},
        LocalExecutor, Runtime,
    };

    fn spawn<T: Send + 'static>(job: impl Future<Output = T> + Send + 'static) -> RemoteTask<T> {
        Spawner::current().unwrap().spawn(job).ok().unwrap()
    }
    async fn join<T>(task: RemoteTask<T>) -> T {
        task.await.unwrap()
    }
    tests!(
        spawn,
        join,
        yield_now(),
        mpsc::bounded,
        channel::bounded,
        Ok
    );

    pub fn run(place: &str, test: &'static str, workers: usize, window: Duration) -> f64 {
        if place == "local" {
            let batch = super::batch(test);
            let executor = LocalExecutor::new();
            return calibrated(window, |count| {
                executor.run_until(async {
                    local_spawn_join!(
                        count,
                        batch,
                        |job| executor.spawn_local(job),
                        async |task: ritsu::Task<usize>| task.await.unwrap()
                    )
                })
            });
        }
        let runtime = Runtime::new(workers, 1024).unwrap();
        calibrated(window, |count| match place {
            "outside" => runtime.block_on(work(test, count)),
            _ => runtime.block_on(async { join(spawn(work(test, count))).await }),
        })
    }

    pub fn memory(timer: bool) {
        let runtime = Runtime::new(2, MILLION).unwrap();
        resident(|polled| {
            if timer {
                let job = sleeps(polled, || ritsu::time::sleep(HOUR));
                runtime.spawn(job).ok().unwrap().detach();
            } else {
                runtime.spawn(waits(polled)).ok().unwrap().detach();
            }
        });
    }
}

mod on_tokio {
    use super::*;
    use tokio::{
        runtime::Builder,
        sync::mpsc,
        task::{spawn_local, yield_now, JoinHandle, LocalSet},
    };

    async fn join<T>(task: JoinHandle<T>) -> T {
        task.await.unwrap()
    }
    // Tokio has no channel with several receivers. Its users take this crate.
    tests!(
        tokio::spawn,
        join,
        yield_now(),
        mpsc::channel,
        async_channel::bounded,
        Some
    );

    pub fn run(place: &str, test: &'static str, workers: usize, window: Duration) -> f64 {
        if place == "local" {
            let batch = super::batch(test);
            let runtime = Builder::new_current_thread().enable_all().build().unwrap();
            let local = LocalSet::new();
            return calibrated(window, |count| {
                local.block_on(&runtime, async {
                    local_spawn_join!(count, batch, spawn_local, join)
                })
            });
        }
        let runtime = Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .build()
            .unwrap();
        calibrated(window, |count| match place {
            "outside" => runtime.block_on(work(test, count)),
            _ => runtime.block_on(async { join(tokio::spawn(work(test, count))).await }),
        })
    }

    pub fn memory(timer: bool) {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        resident(|polled| {
            if timer {
                drop(runtime.spawn(sleeps(polled, || tokio::time::sleep(HOUR))));
            } else {
                drop(runtime.spawn(waits(polled)));
            }
        });
    }
}

mod on_smol {
    use super::*;
    use smol::{channel::bounded, future::yield_now, LocalExecutor, Task, Timer};

    async fn join<T>(task: Task<T>) -> T {
        task.await
    }
    tests!(smol::spawn, join, yield_now(), bounded, bounded, Ok);

    pub fn run(place: &str, test: &'static str, workers: usize, window: Duration) -> f64 {
        if place == "local" {
            let batch = super::batch(test);
            let executor = LocalExecutor::new();
            return calibrated(window, |count| {
                smol::block_on(executor.run(async {
                    local_spawn_join!(count, batch, |job| executor.spawn(job), join)
                }))
            });
        }
        // The global executor reads this when it starts.
        std::env::set_var("SMOL_THREADS", workers.to_string());
        calibrated(window, |count| match place {
            "outside" => smol::block_on(work(test, count)),
            _ => smol::block_on(async { join(smol::spawn(work(test, count))).await }),
        })
    }

    pub fn memory(timer: bool) {
        std::env::set_var("SMOL_THREADS", "2");
        resident(|polled| {
            if timer {
                smol::spawn(sleeps(polled, || Timer::after(HOUR))).detach();
            } else {
                smol::spawn(waits(polled)).detach();
            }
        });
    }
}

#[cfg(feature = "proto")]
mod on_proto {
    use super::*;
    use ritsu::{
        channel::{self, mpsc},
        coop::yield_now,
    };
    use ritsu_core_proto::{
        local::{spawn_local, LocalTask},
        runtime::Spawner,
        source::sleep,
        task::Handle,
    };

    fn spawn<T: Send + 'static>(job: impl Future<Output = T> + Send + 'static) -> Handle<T> {
        Spawner::current().unwrap().spawn(job)
    }
    async fn join<T>(task: Handle<T>) -> T {
        task.await.unwrap()
    }
    tests!(
        spawn,
        join,
        yield_now(),
        mpsc::bounded,
        channel::bounded,
        Ok
    );

    pub fn run(place: &str, test: &'static str, workers: usize, window: Duration) -> f64 {
        let runtime = baseline::prototype_builder(workers).build().unwrap();
        if place == "local" {
            let batch = super::batch(test);
            return calibrated(window, |count| {
                let job = runtime.spawn(async move {
                    // The parent can move, so all local tasks belong to a local one.
                    let (done, result) = ritsu::channel::oneshot::channel();
                    spawn_local(async move {
                        let time = local_spawn_join!(
                            count,
                            batch,
                            spawn_local,
                            async |task: LocalTask<usize>| task.await.unwrap()
                        );
                        done.send(time).unwrap();
                    })
                    .detach();
                    result.await.unwrap()
                });
                runtime.block_on(job).unwrap()
            });
        }
        let spawner = runtime.spawner();
        calibrated(window, |count| match place {
            "outside" => {
                // `spawn` needs a worker, and this thread is none.
                let batch = if test == "spawn-1" { 1 } else { 1000 };
                runtime.block_on(async {
                    local_spawn_join!(count, batch, |job| spawner.spawn(job), join)
                })
            }
            _ => runtime.block_on(join(runtime.spawn(work(test, count)))),
        })
    }

    pub fn memory(timer: bool) {
        let runtime = baseline::prototype_builder(2).build().unwrap();
        resident(|polled| {
            if timer {
                runtime.spawn(sleeps(polled, || sleep(HOUR))).detach();
            } else {
                runtime.spawn(waits(polled)).detach();
            }
        });
    }
}

fn batch(test: &str) -> usize {
    match test {
        "spawn-1" => 1,
        "spawn-1000" => 1000,
        other => panic!("{other} does not run on a local executor"),
    }
}

async fn waits(polled: Arc<AtomicUsize>) {
    polled.fetch_add(1, Ordering::Release);
    pending().await
}

/// The future is made here, because an argument would be stored twice.
async fn sleeps<F: Future>(polled: Arc<AtomicUsize>, sleep: impl FnOnce() -> F) {
    polled.fetch_add(1, Ordering::Release);
    sleep().await;
}

/// Print the growth of the resident set for each of a million waiting tasks.
fn resident(spawn: impl Fn(Arc<AtomicUsize>)) {
    let polled = Arc::new(AtomicUsize::new(0));
    // The first tasks start what the runtime creates on demand.
    let first = 1000;
    let wait = |count| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while polled.load(Ordering::Acquire) < count {
            assert!(Instant::now() < deadline, "tasks did not start");
            thread::sleep(Duration::from_millis(5));
        }
    };
    (0..first).for_each(|_| spawn(polled.clone()));
    wait(first);
    let before = resident_bytes();
    (first..MILLION).for_each(|_| spawn(polled.clone()));
    wait(MILLION);
    println!(
        "{:.3}",
        (resident_bytes() - before) / (MILLION - first) as f64
    );
    std::process::exit(0);
}

/// Zero outside Linux.
fn resident_bytes() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
    let kib = line.and_then(|line| line.split_whitespace().next()?.parse::<f64>().ok());
    kib.unwrap_or(0.0) * 1024.0
}

fn main() {
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    if std::env::args().nth(1).as_deref() == Some("--lse-receipt") {
        lse_probe::run();
        return;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if let [runtime, "memory", kind] = args[..] {
        let timer = kind == "timer";
        return match runtime {
            "ritsu" => on_ritsu::memory(timer),
            "tokio" => on_tokio::memory(timer),
            "smol" => on_smol::memory(timer),
            #[cfg(feature = "proto")]
            "proto" => on_proto::memory(timer),
            _ => panic!("unknown runtime {runtime}"),
        };
    }
    let [runtime, place, test, workers, window] = args[..] else {
        panic!("usage: bench RUNTIME outside|inside|local TEST WORKERS WINDOW_MS");
    };
    let test = String::leak(test.to_string());
    let workers = workers.parse().unwrap();
    let window = Duration::from_millis(window.parse().unwrap());
    let nanos = match runtime {
        "ritsu" => on_ritsu::run(place, test, workers, window),
        "tokio" => on_tokio::run(place, test, workers, window),
        "smol" => on_smol::run(place, test, workers, window),
        #[cfg(feature = "proto")]
        "proto" => on_proto::run(place, test, workers, window),
        _ => panic!("unknown runtime {runtime}"),
    };
    println!("{nanos:.3}");
    // Shutdown is not part of this comparison.
    std::process::exit(0);
}
