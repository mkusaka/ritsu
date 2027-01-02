//! Does one kind of work a given number of times, for strace. perf/baseline.py
//! runs it with N and 2N operations and divides the difference by N, so the
//! start and the end of the process do not count.
//!
//!     probe RUNTIME echo|http|accept|sleep|wake N
//!
//! The servers print their address and leave when stdin closes. A client in
//! another process sends one request at a time or opens connections in turn.
#![deny(unsafe_code)]
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[allow(
    unsafe_code,
    reason = "The receipt exports three debugger marker symbols."
)]
#[path = "../../../lse-probe.rs"]
mod lse_probe;
use std::{
    future::Future,
    io::Read,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};

#[path = "probe/swap.rs"]
mod swap;

const WORKERS: usize = 2;
const SIZE: usize = 64;

fn population(work: &str) -> Option<usize> {
    match work {
        "sleep-1" => Some(1),
        "sleep-100" => Some(100),
        "sleep-10000" => Some(10_000),
        _ => None,
    }
}

fn any_port() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

async fn sleep_lateness<F: Future<Output = ()>>(count: usize, sleep: impl Fn(Duration) -> F) {
    let delay = Duration::from_millis(1);
    let mut latest = Duration::ZERO;
    for _ in 0..count {
        let due = std::time::Instant::now() + delay;
        sleep(delay).await;
        latest = latest.max(std::time::Instant::now().saturating_duration_since(due));
    }
    println!("{}", latest.as_nanos());
}

// Release a fixed population together. No barrier or messaging per sleep.
fn sleepers<F: Future<Output = ()> + Send + 'static>(
    population: usize,
    turns: usize,
    spawn: impl Fn(swap::Job),
    sleep: fn(Duration) -> F,
) {
    use std::{future::poll_fn, sync::mpsc, time::Instant};
    let (ready, wait) = mpsc::channel();
    let (done, receive) = mpsc::channel();
    let start = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // A zero turn count is a separate, traced steady-state window.
    let progress: Arc<Vec<_>> = Arc::new((0..population).map(|_| AtomicUsize::new(0)).collect());
    for id in 0..population {
        let completed = progress.clone();
        let (mut ready, done, start) = (Some(ready.clone()), done.clone(), start.clone());
        spawn(Box::pin(async move {
            let mut samples = Vec::with_capacity(turns);
            poll_fn(|cx| {
                if let Some(tx) = ready.take() {
                    tx.send(cx.waker().clone()).unwrap();
                }
                if start.load(Ordering::Acquire) {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
            let delay = Duration::from_millis(1);
            if turns == 0 {
                let mut n = 0;
                while start.load(Ordering::Acquire) {
                    sleep(delay).await;
                    n += 1;
                    completed[id].store(n, Ordering::Release);
                }
            }
            for _ in 0..turns {
                let due = Instant::now() + delay;
                sleep(delay).await;
                samples.push(
                    Instant::now()
                        .checked_duration_since(due)
                        .expect("early sleep")
                        .as_nanos(),
                );
            }
            done.send(samples).unwrap();
        }));
    }
    drop((ready, done));
    let wakers: Vec<_> = wait.into_iter().collect();
    assert_eq!(wakers.len(), population);
    start.store(true, Ordering::Release);
    for waker in wakers {
        waker.wake();
    }
    if turns == 0 {
        let snapshot = || {
            progress
                .iter()
                .map(|n| n.load(Ordering::Acquire))
                .collect::<Vec<_>>()
        };
        while progress.iter().any(|n| n.load(Ordering::Acquire) < 5) {
            thread::sleep(Duration::from_millis(10));
        }
        let before = snapshot();
        println!("WINDOW_BEGIN");
        thread::sleep(Duration::from_secs(2));
        let after = snapshot();
        println!("WINDOW_END");
        start.store(false, Ordering::Release);
        assert_eq!(receive.into_iter().count(), population);
        let delta: Vec<_> = after.iter().zip(before).map(|(a, b)| a - b).collect();
        assert!(delta.iter().all(|&n| n > 0));
        println!(
            "{} {}",
            delta.iter().sum::<usize>(),
            delta.iter().min().unwrap()
        );
        return;
    }
    let mut samples: Vec<_> = receive.into_iter().flatten().collect();
    let n = samples.len();
    assert_eq!(n, population * turns);
    let max = samples.iter().max().unwrap().to_owned();
    let p99 = samples.select_nth_unstable((99 * n).div_ceil(100) - 1).1;
    println!("{n} {p99} {max}");
}

fn until_closed() {
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
}

// The runtime adapters differ; the work done before each barrier does not.
macro_rules! swap_arm {
    ($workers:ident, $build:expr, |$runtime:ident, $job:ident| $spawn:expr, $shutdown:expr, $inside:expr, $turn:expr) => {
        pub fn swap(work: &str, count: usize, $workers: usize) {
            match work {
                "lifecycle" | "lifecycle-smoke" => {
                    swap::lifecycle(
                        count,
                        work == "lifecycle",
                        || $build,
                        |$runtime, $job| $spawn,
                        $shutdown,
                    );
                }
                "help" | "help-bare" | "held-timer" | "held-socket" | "held-forward" => {
                    let runtime = $build;
                    let start = |$job: swap::Job| {
                        let $runtime = &runtime;
                        $spawn
                    };
                    let pause = |time| -> swap::Job {
                        Box::pin(async move {
                            sleep(time).await;
                        })
                    };
                    swap::help(count, work, start, $inside, pause, || Box::pin($turn));
                    ($shutdown)(runtime);
                }
                "idle-sockets" => {
                    let runtime = $build;
                    let peers = swap::idle(count, |socket, ready| {
                        let $runtime = &runtime;
                        let $job = Box::pin(async move {
                            let mut socket = TcpStream::from_std(socket).unwrap();
                            swap::idle_wait(socket.read_exact(&mut [0]), sleep(swap::FAR), ready)
                                .await;
                        });
                        $spawn
                    });
                    ($shutdown)(runtime);
                    drop(peers);
                }
                _ => panic!("unknown swap work {work}"),
            }
        }
    };
}

mod on_ritsu {
    use super::*;
    use ritsu::{
        io::{TcpListener, TcpStream},
        runtime::Spawner,
        time::sleep,
        Runtime,
    };
    use ritsu_http::{proto::Status, serve, Exchange, Response, ServeConfig};

    swap_arm!(
        workers,
        Runtime::new(workers, 1024).unwrap(),
        |rt, job| rt.spawn(job).ok().unwrap().detach(),
        |rt: Runtime| rt.shutdown_timeout(swap::LIMIT).unwrap(),
        |job| Spawner::current()
            .unwrap()
            .spawn(job)
            .ok()
            .unwrap()
            .detach(),
        ritsu::coop::yield_now()
    );

    async fn echo(mut socket: TcpStream) {
        let mut frame = [0; SIZE];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    async fn accept(listener: TcpListener) {
        let spawner = Spawner::current().unwrap();
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            spawner.spawn(echo(socket)).ok().unwrap().detach();
        }
    }

    pub fn run(work: &str, count: usize) {
        if let Some(n) = population(work) {
            let runtime = Runtime::new(WORKERS, n).unwrap();
            return sleepers(
                n,
                count,
                |job| runtime.spawn(job).ok().unwrap().detach(),
                sleep,
            );
        }
        let runtime = Runtime::new(WORKERS, 1024).unwrap();
        match work {
            "echo" | "accept" => {
                let listener = TcpListener::bind(any_port()).unwrap();
                println!("{}", listener.local_addr().unwrap());
                runtime.spawn(accept(listener)).ok().unwrap().detach();
                until_closed();
            }
            "http" => {
                let listener = TcpListener::bind(any_port()).unwrap();
                println!("{}", listener.local_addr().unwrap());
                let handler = |mut exchange: Exchange<TcpStream>| async move {
                    exchange.respond(Response::text(Status::OK, "hello")).await
                };
                let config = ServeConfig::default();
                let token = ritsu::sync::CancellationToken::new();
                let server = serve(listener, runtime.spawner(), config, token, handler);
                runtime.spawn(server).ok().unwrap().detach();
                until_closed();
            }
            "sleep-lateness" => {
                let task = runtime.spawn(sleep_lateness(count, sleep));
                runtime.block_on(task.ok().unwrap()).unwrap();
            }
            "sleep" => {
                let task = runtime.spawn(async move {
                    for _ in 0..count {
                        sleep(Duration::from_millis(1)).await;
                    }
                });
                runtime.block_on(task.ok().unwrap()).unwrap();
            }
            _ => panic!("unknown work {work}"),
        }
    }

    pub fn wake(count: usize) {
        let runtime = Runtime::new(WORKERS, 1024).unwrap();
        ring(count, |job| runtime.spawn(job).ok().unwrap().detach());
    }
}

mod on_tokio {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        runtime::{Builder, Runtime},
        time::sleep,
    };

    swap_arm!(
        workers,
        start(workers),
        |rt, job| drop(rt.spawn(job)),
        |rt: Runtime| rt.shutdown_timeout(swap::LIMIT),
        |job| drop(tokio::spawn(job)),
        tokio::task::yield_now()
    );

    fn start(workers: usize) -> Runtime {
        Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .build()
            .unwrap()
    }

    async fn echo(mut socket: TcpStream) {
        let mut frame = [0; SIZE];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    async fn accept() {
        let listener = TcpListener::bind(any_port()).await.unwrap();
        println!("{}", listener.local_addr().unwrap());
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            tokio::spawn(echo(socket));
        }
    }

    pub fn run(work: &str, count: usize) {
        let runtime = start(WORKERS);
        if let Some(n) = population(work) {
            return sleepers(n, count, |job| drop(runtime.spawn(job)), sleep);
        }
        match work {
            "echo" | "accept" => {
                runtime.spawn(accept());
                until_closed();
            }
            "sleep-lateness" => {
                let task = runtime.spawn(sleep_lateness(count, sleep));
                runtime.block_on(task).unwrap();
            }
            "sleep" => {
                let task = runtime.spawn(async move {
                    for _ in 0..count {
                        sleep(Duration::from_millis(1)).await;
                    }
                });
                runtime.block_on(task).unwrap();
            }
            _ => panic!("unknown work {work}"),
        }
    }

    pub fn wake(count: usize) {
        let runtime = start(WORKERS);
        ring(count, |job| drop(runtime.spawn(job)));
    }
}

mod on_smol {
    use super::*;
    use smol::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        Timer,
    };

    async fn echo(mut socket: TcpStream) {
        let mut frame = [0; SIZE];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    async fn accept() {
        let listener = TcpListener::bind(any_port()).await.unwrap();
        println!("{}", listener.local_addr().unwrap());
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            smol::spawn(echo(socket)).detach();
        }
    }

    pub fn run(work: &str, count: usize) {
        match work {
            "echo" | "accept" => {
                smol::spawn(accept()).detach();
                until_closed();
            }
            "sleep" => smol::block_on(smol::spawn(async move {
                for _ in 0..count {
                    Timer::after(Duration::from_millis(1)).await;
                }
            })),
            _ => panic!("unknown work {work}"),
        }
    }

    pub fn wake(count: usize) {
        ring(count, |job| smol::spawn(job).detach());
    }
}

#[cfg(feature = "proto")]
mod on_proto {
    use super::*;
    use ritsu_core_proto::{
        net::{TcpListener, TcpStream},
        runtime::{Runtime, Spawner},
        source::sleep,
    };

    swap_arm!(
        workers,
        baseline::prototype_builder(workers)
            .limit(workers * 1024)
            .watch(watch())
            .build()
            .unwrap(),
        |rt, job| rt.spawn(job).detach(),
        |rt: Runtime| rt.shutdown(swap::LIMIT).unwrap(),
        |job| Spawner::current().unwrap().spawn(job).detach(),
        ritsu::coop::yield_now()
    );

    /// How often a worker looks at the others. Zero switches these looks off, which plants the
    /// loss of help that the `help` probe has to find.
    fn watch() -> Option<Duration> {
        let every = std::env::var("PROTO_WATCH_US").map_or(1000, |text| text.parse().unwrap());
        (every > 0).then_some(Duration::from_micros(every))
    }

    async fn echo(mut socket: TcpStream) {
        let mut frame = [0; SIZE];
        while socket.read_exact(&mut frame).await.is_ok() {
            if socket.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    async fn accept() {
        let listener = TcpListener::bind(any_port()).unwrap();
        println!("{}", listener.local_addr().unwrap());
        let spawner = Spawner::current().unwrap();
        loop {
            let socket = listener.accept().await.unwrap();
            spawner.spawn(echo(socket)).detach();
        }
    }

    #[cfg(feature = "proto-counters")]
    fn rescue_marks(all: &[(&str, u64)]) -> [u64; 3] {
        ["looks", "calls", "moves"].map(|name| all.iter().find(|part| part.0 == name).unwrap().1)
    }

    #[cfg(all(test, feature = "proto-counters"))]
    #[test]
    fn a_patrol_after_a_handover_counts_without_a_sleep_limit() {
        let marks = [("limits", 0), ("looks", 1), ("calls", 0), ("moves", 1)];
        assert_eq!(rescue_marks(&marks), [1, 0, 1]);
    }

    /// How long a task queued behind a blocked turn waits, in microseconds. Count rounds
    /// with a patrol and rounds with a call. The timer's eager handover can already have
    /// woken the peer, so a patrol after leaving sleep need not count as a sleep limit.
    async fn rescue(work: &str, count: usize) {
        fn child() -> Duration {
            let start = std::time::Instant::now();
            let (done, wait) = std::sync::mpsc::channel();
            Spawner::current()
                .unwrap()
                .spawn(async move { done.send(start.elapsed()).unwrap() })
                .detach();
            wait.recv_timeout(Duration::from_secs(5)).expect("no help")
        }

        #[cfg(feature = "proto-counters")]
        let marks = || rescue_marks(&ritsu_core_proto::runtime::counts());
        #[cfg(not(feature = "proto-counters"))]
        let marks = || [0u64; 3];
        let (mut looks, mut calls) = (0usize, 0usize);
        let mut waits = Vec::with_capacity(count);
        for round in 0..count {
            if work == "rescue-series" && round % 8 == 0 {
                sleep(Duration::from_millis(50)).await;
                // Warm the lookout on a first stall, not included in the series percentile.
                let before = marks();
                child();
                #[cfg(feature = "proto-counters")]
                assert_eq!(marks()[2] - before[2], 1, "moves in the first stall");
                #[cfg(not(feature = "proto-counters"))]
                let _ = before;
            }
            let pause = if work == "rescue-first" {
                // Expire even the longest trial hold before rearming.
                125
            } else {
                round as u64 % 7
            };
            if work == "rescue-series" && pause == 0 {
                ritsu::coop::yield_now().await;
            } else {
                sleep(Duration::from_millis(pause)).await;
            }
            if work == "rescue-first" {
                // Clear the fast rearm sample without offering a child. Sweep one
                // slow interval before starting the poll that actually needs help.
                thread::sleep(Duration::from_micros(12_000 + 100 * (round as u64 % 100)));
                ritsu::coop::yield_now().await;
            }
            let before = marks();
            waits.push(child());
            let after = marks();
            #[cfg(feature = "proto-counters")]
            assert_eq!(after[2] - before[2], 1, "moves in round {round}");
            looks += usize::from(after[0] > before[0]);
            calls += usize::from(after[1] > before[1]);
        }
        waits.sort_unstable();
        let at = |share: f64| waits[(count as f64 * share) as usize].as_secs_f64() * 1e6;
        println!(
            "{:.0},{:.0},{:.0},{looks},{calls}",
            at(0.5),
            at(0.99),
            at(0.999)
        );
    }

    fn lookout_marks() -> [u64; 4] {
        #[cfg(feature = "proto-counters")]
        {
            let counts = ritsu_core_proto::runtime::counts();
            [
                "lookout_looks",
                "lookout_finds",
                "lookout_retries",
                "lookout_rests",
            ]
            .map(|name| counts.iter().find(|part| part.0 == name).unwrap().1)
        }
        #[cfg(not(feature = "proto-counters"))]
        [0; 4]
    }

    async fn bounded_stall(millis: u64) -> (u128, bool) {
        use std::time::Instant;
        let start = Instant::now();
        let child = Spawner::current().unwrap().spawn(async { Instant::now() });
        thread::sleep(Duration::from_millis(millis));
        let end = Instant::now();
        let ran = child.await.unwrap();
        (ran.duration_since(start).as_micros(), ran >= end)
    }

    fn report_lookout(label: &str, since: std::time::Instant, before: [u64; 4]) {
        let elapsed = since.elapsed().as_secs_f64();
        let after = lookout_marks();
        let [looks, finds, retries, rests] = std::array::from_fn(|i| after[i] - before[i]);
        println!(
            "counts,{label},{:.3},{finds},{retries},{rests},{elapsed:.6}",
            looks as f64 / elapsed
        );
    }

    async fn hold_gaps(work: &str, count: usize) {
        use std::time::Instant;
        let mut seed = 1u32;
        let resting = work == "rescue-rest";
        let cohorts: &[&str] = if resting {
            &["rest"]
        } else {
            &["short", "long"]
        };
        for &label in cohorts {
            // Start each cohort with a lasting stall; log it outside the
            // percentiles so the first slow confirmation cannot hide recurrence.
            let (wait, missed) = bounded_stall(15).await;
            println!("seed,{label},{wait},{}", u8::from(missed));
            ritsu::coop::yield_now().await;
            let mut attempts = Vec::with_capacity(count);
            let before = lookout_marks();
            let since = Instant::now();
            for round in 0..count {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let gap = if resting {
                    25 + seed as u64 % 76
                } else if label == "long" {
                    9 + seed as u64 % 92
                } else {
                    9 + round as u64 % 22
                };
                let gap_start = Instant::now();
                if resting {
                    sleep(Duration::from_millis(gap)).await;
                    // Sweep the phase after the first fast baseline, too.
                    thread::sleep(Duration::from_micros(100 * (round as u64 % 120)));
                } else {
                    // Keep an owner in a running poll; the other worker can sleep and help.
                    compute(gap as usize);
                }
                ritsu::coop::yield_now().await;
                let actual_gap = gap_start.elapsed().as_micros();
                let (wait, missed) = bounded_stall(4).await;
                attempts.push((gap, actual_gap, wait, missed));
            }
            report_lookout(label, since, before);
            for (gap, actual_gap, wait, missed) in attempts {
                println!(
                    "attempt,{label},{gap},{actual_gap},{wait},{}",
                    u8::from(missed)
                );
            }
        }
    }

    async fn rare_finds(seconds: usize) {
        use std::time::Instant;
        let since = Instant::now();
        let before = lookout_marks();
        let mut missed = 0;
        for tick in 1..=500 * seconds {
            let due = since + Duration::from_millis(2 * tick as u64);
            sleep(due.saturating_duration_since(Instant::now())).await;
            if tick % 500 == 250 {
                missed += usize::from(bounded_stall(15).await.1);
            }
        }
        report_lookout("rare", since, before);
        println!("rare,{seconds},{missed}");
    }

    /// A socket wakes a task that then blocks for 10 ms. Just after it began, others send a
    /// byte each, while the worker that left the event queue does not come back. Prints how
    /// long these bytes wait, in microseconds, for one of them and for the last of eight.
    fn gap(count: usize, runtime: &ritsu_core_proto::runtime::Runtime) {
        use std::{io::Write, net, sync::mpsc, time::Instant};
        let listener = net::TcpListener::bind(any_port()).unwrap();
        let pair = || {
            let client = net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.set_nodelay(true).unwrap();
            (
                client,
                TcpStream::from_std(listener.accept().unwrap().0).unwrap(),
            )
        };
        let (mut first, mut blocking) = pair();
        let (begun, began) = mpsc::channel();
        let job = async move {
            while blocking.read_exact(&mut [0]).await.is_ok() {
                begun.send(()).unwrap();
                thread::sleep(Duration::from_millis(10));
            }
        };
        runtime.spawn(job).detach();
        let (got, arrived) = mpsc::channel();
        let mut others: Vec<_> = (0..8)
            .map(|_| {
                let (client, mut server) = pair();
                let got = got.clone();
                let job = async move {
                    while server.read_exact(&mut [0]).await.is_ok() {
                        got.send(Instant::now()).unwrap();
                    }
                };
                runtime.spawn(job).detach();
                client
            })
            .collect();
        let mut texts = Vec::new();
        for burst in [1, 8] {
            let mut waits = Vec::with_capacity(count);
            for round in 0..count {
                // Both workers sleep, and the one without the event queue has used up a
                // different part of its first millisecond each time. After a longer rest
                // it is woken at once, which is the easy case.
                let pause = 97 * (round as u64 % 13);
                let quiet = Instant::now();
                while quiet.elapsed() < Duration::from_micros(10_300 + pause) {
                    if quiet.elapsed() < Duration::from_millis(10) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    std::hint::spin_loop();
                }
                first.write_all(&[1]).unwrap();
                began.recv().unwrap();
                let start = Instant::now();
                for client in &mut others[..burst] {
                    client.write_all(&[1]).unwrap();
                }
                let last = (0..burst).map(|_| arrived.recv().unwrap()).max().unwrap();
                waits.push(last.duration_since(start));
            }
            waits.sort_unstable();
            let at = |share: f64| waits[(count as f64 * share) as usize].as_secs_f64() * 1e6;
            texts.push(format!("{:.0},{:.0}", at(0.5), at(0.99)));
        }
        println!("{}", texts.join(","));
    }

    fn compute(count: usize) {
        let end = std::time::Instant::now() + Duration::from_millis(count as u64);
        while std::time::Instant::now() < end {
            std::hint::spin_loop();
        }
    }

    pub fn run(work: &str, count: usize) {
        let builder = baseline::prototype_builder(WORKERS).watch(watch());
        if let Some(n) = population(work) {
            let runtime = builder.limit(n).build().unwrap();
            if std::env::var_os("SLEEP_LOCAL").is_some() {
                return sleepers(
                    n,
                    count,
                    |job| {
                        runtime
                            .spawn(async move {
                                ritsu_core_proto::local::spawn_local(job).detach();
                            })
                            .detach();
                    },
                    sleep,
                );
            }
            return sleepers(n, count, |job| runtime.spawn(job).detach(), sleep);
        }
        let runtime = builder.build().unwrap();
        match work {
            "gap" => gap(count, &runtime),
            "rescue" | "rescue-first" | "rescue-series" => {
                let work = work.to_owned();
                runtime
                    .block_on(runtime.spawn(async move { rescue(&work, count).await }))
                    .unwrap();
            }
            "rescue-active" | "rescue-rest" | "rescue-rare" => {
                let work = work.to_owned();
                runtime
                    .block_on(runtime.spawn(async move {
                        if work == "rescue-rare" {
                            rare_finds(count).await;
                        } else {
                            hold_gaps(&work, count).await;
                        }
                    }))
                    .unwrap();
            }
            // Calls while one worker computes and the other is idle, for each ms.
            "beside" => {
                let task = runtime.spawn(async move { compute(count) });
                runtime.block_on(task).unwrap();
            }
            // Calls of an idle runtime for each ms.
            "idle" => thread::sleep(Duration::from_millis(count as u64)),
            "spawn" => {
                let task = runtime.spawn(async move {
                    for _ in 0..count {
                        let spawner = Spawner::current().unwrap();
                        spawner.spawn(async {}).await.unwrap();
                    }
                });
                runtime.block_on(task).unwrap();
            }
            "echo" | "accept" => {
                runtime.spawn(accept()).detach();
                until_closed();
            }
            "sleep-lateness" => {
                let task = runtime.spawn(sleep_lateness(count, sleep));
                runtime.block_on(task).unwrap();
            }
            "sleep" => {
                let task = runtime.spawn(async move {
                    for _ in 0..count {
                        sleep(Duration::from_millis(1)).await;
                    }
                });
                runtime.block_on(task).unwrap();
            }
            "wake" => ring(count, |job| runtime.spawn(job).detach()),
            _ => panic!("unknown work {work}"),
        }
    }
}

/// Wake a task on a worker from this thread. The pause lets the worker go to
/// sleep first, so each wake is one of an idle runtime. The pause is itself one
/// call of clock_nanosleep, which the script leaves out.
fn ring(count: usize, spawn: impl Fn(Bell)) {
    let bell = Bell::default();
    spawn(bell.clone());
    for seen in 0..=count {
        while bell.0.polls.load(Ordering::Acquire) == seen {
            thread::sleep(Duration::from_millis(1));
        }
        // Not under the lock, so the task never waits for this thread.
        let waker = bell.0.waker.lock().unwrap().clone().unwrap();
        waker.wake();
    }
}

#[derive(Clone, Default)]
struct Bell(Arc<Shared>);

#[derive(Default)]
struct Shared {
    polls: AtomicUsize,
    waker: Mutex<Option<Waker>>,
}

impl Future for Bell {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        *self.0.waker.lock().unwrap() = Some(cx.waker().clone());
        self.0.polls.fetch_add(1, Ordering::Release);
        Poll::Pending
    }
}

fn main() {
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    if std::env::args().nth(1).as_deref() == Some("--lse-receipt") {
        lse_probe::run();
        return;
    }
    std::env::set_var("SMOL_THREADS", WORKERS.to_string());
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [runtime, work, count, workers] = &args[..] {
        let (count, workers) = (count.parse().unwrap(), workers.parse().unwrap());
        if work.starts_with("held-") {
            assert_eq!(runtime, "proto");
        }
        match runtime.as_str() {
            "ritsu" => on_ritsu::swap(work, count, workers),
            "tokio" => on_tokio::swap(work, count, workers),
            #[cfg(feature = "proto")]
            "proto" => on_proto::swap(work, count, workers),
            _ => panic!("unknown swap runtime {runtime}"),
        }
        return;
    }
    let [runtime, work, count] = &args[..] else {
        panic!("usage: probe RUNTIME echo|http|accept|sleep|wake N");
    };
    let count = count.parse().unwrap();
    match (runtime.as_str(), work.as_str()) {
        ("ritsu", "wake") => on_ritsu::wake(count),
        ("tokio", "wake") => on_tokio::wake(count),
        ("smol", "wake") => on_smol::wake(count),
        #[cfg(feature = "proto")]
        ("proto", work) => on_proto::run(work, count),
        ("ritsu", work) => on_ritsu::run(work, count),
        ("tokio", work) => on_tokio::run(work, count),
        ("smol", work) => on_smol::run(work, count),
        _ => panic!("unknown runtime {runtime}"),
    }
    // Shutdown is not part of this comparison.
    std::process::exit(0);
}
