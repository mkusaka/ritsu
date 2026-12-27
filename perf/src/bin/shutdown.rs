//! Shutdown cost with retained handles and a known count of started tasks.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;

use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const LIMIT: Duration = Duration::from_secs(30);
const CAPACITY: usize = 32;

struct Body {
    started: Option<mpsc::Sender<()>>,
    dropped: Arc<AtomicUsize>,
}

impl Future for Body {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if let Some(started) = self.started.take() {
            started.send(()).unwrap();
        }
        Poll::Pending
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

struct Batch<H> {
    handles: Vec<H>,
    dropped: Arc<AtomicUsize>,
}

fn prepare<H>(tasks: usize, mut spawn: impl FnMut(Body) -> H) -> Batch<H> {
    let (started, ready) = mpsc::channel();
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::with_capacity(tasks);
    for _ in 0..tasks {
        handles.push(spawn(Body {
            started: Some(started.clone()),
            dropped: dropped.clone(),
        }));
    }
    drop(started);
    for _ in 0..tasks {
        ready.recv_timeout(LIMIT).unwrap();
    }
    assert_eq!(dropped.load(Ordering::Relaxed), 0);
    Batch { handles, dropped }
}

fn measure<H>(name: &str, workers: usize, round: usize, batch: Batch<H>, stop: impl FnOnce()) {
    let tasks = batch.handles.len();
    let alloc = Region::new(GLOBAL);
    let start = Instant::now();
    stop();
    let ns = start.elapsed().as_nanos();
    let stats = alloc.change();
    assert_eq!(batch.dropped.load(Ordering::Relaxed), tasks);
    drop(batch);
    println!(
        "{name},{workers},{tasks},{round},{ns},{},{}",
        stats.allocations, stats.bytes_allocated
    );
}

fn sample(name: &str, workers: usize, tasks: usize, round: usize) {
    if name == "tokio" {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .build()
            .unwrap();
        let batch = prepare(tasks, |body| rt.spawn(body));
        measure(name, workers, round, batch, || rt.shutdown_timeout(LIMIT));
    } else {
        let start: backends::Start = match name {
            "fixed" => ritsu::Runtime::new,
            #[cfg(target_has_atomic = "64")]
            "embedded" => backends::embedded,
            #[cfg(target_has_atomic = "64")]
            "atomic" => backends::atomic,
            _ => unreachable!(),
        };
        let rt = start(workers, CAPACITY).unwrap();
        // Stealing temporarily reserves both workers' seats for one job.
        // A single nonblocking scan can report Full during that interval.
        // Keep all tasks movable and bound admission before measuring stop.
        let deadline = Instant::now() + LIMIT;
        let executor = ritsu::LocalExecutor::new();
        let batch = prepare(tasks, |body| {
            executor
                .run_until(ritsu::time::timeout_at(deadline, rt.spawn_wait(body)))
                .expect("shutdown benchmark admission timed out")
                .expect("shutdown benchmark admission closed")
        });
        measure(name, workers, round, batch, || {
            rt.shutdown_timeout(LIMIT).unwrap()
        });
    }
}

fn main() {
    let mut names = [
        "tokio",
        "fixed",
        #[cfg(target_has_atomic = "64")]
        "embedded",
        #[cfg(target_has_atomic = "64")]
        "atomic",
    ];
    println!("backend,workers,started_tasks,round,shutdown_ns,allocations,allocated_bytes");
    for workers in [1, 4] {
        for tasks in [0, workers * CAPACITY] {
            for round in 0..8 {
                for name in names {
                    sample(name, workers, tasks, round);
                }
                names.rotate_left(1);
            }
        }
    }
}
