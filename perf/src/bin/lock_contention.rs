//! Four independent async drivers racing on one shared lock. Timing
//! excludes thread startup, sample sorting, and worker teardown.
use ritsu::LocalExecutor;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    },
    thread,
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const WORKERS: usize = 4;
const N: usize = 2048;

macro_rules! sample {
    ($name:literal,$kind:literal,$round:expr,$id:ident,$times:ident,$start:ident,$body:block) => {{
        let ready = &Barrier::new(WORKERS + 1);
        let go = &Barrier::new(WORKERS + 1);
        let done = &Barrier::new(WORKERS + 1);
        let exit = &Barrier::new(WORKERS + 1);
        let (elapsed, stats, mut workers) = thread::scope(|scope| {
            let jobs: Vec<_> = (0..WORKERS)
                .map(|$id| {
                    scope.spawn(move || {
                        let driver = LocalExecutor::new();
                        let budget = std::env::var("RITSU_PROBE_BUDGET")
                            .ok()
                            .map(|s| s.parse::<u16>().unwrap())
                            .unwrap_or(0);
                        let mut $times = Vec::<u128>::with_capacity(N);
                        ready.wait();
                        go.wait();
                        driver.run_until_with_spin_budget(
                            async {
                                for _ in 0..N {
                                    let $start = Instant::now();
                                    $body
                                }
                            },
                            budget,
                        );
                        done.wait();
                        exit.wait();
                        $times
                    })
                })
                .collect();
            ready.wait();
            let region = Region::new(GLOBAL);
            let start = Instant::now();
            go.wait();
            done.wait();
            let elapsed = start.elapsed().as_nanos();
            let stats = region.change();
            exit.wait();
            let workers: Vec<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
            (elapsed, stats, workers)
        });
        let mut all = Vec::with_capacity(WORKERS * N);
        let mut worst = 0;
        for worker in &mut workers {
            assert_eq!(worker.len(), N);
            worker.sort_unstable();
            worst = worst.max(worker[(99 * N).div_ceil(100) - 1]);
            all.extend_from_slice(worker);
        }
        all.sort_unstable();
        let p = |n: usize| all[(all.len() * n).div_ceil(1000) - 1];
        println!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            $name,
            $kind,
            $round,
            WORKERS,
            N,
            elapsed,
            p(500),
            p(950),
            p(990),
            p(999),
            all[all.len() - 1],
            worst,
            stats.allocations,
            stats.bytes_allocated
        );
    }};
}

macro_rules! grant {
    (tokio,$sem:ident) => {
        $sem.clone().acquire_owned().await.unwrap()
    };
    (ritsu,$sem:ident) => {
        $sem.acquire().await
    };
    (arc,$sem:ident) => {
        $sem.acquire_arc().await
    };
}
macro_rules! suite {
    ($name:literal,$sync:ident,$grant:ident,$round:expr) => {{
        let mutex = &$sync::Mutex::new(0usize);
        sample!($name, "mutex", $round, _id, times, start, {
            let mut value = mutex.lock().await;
            times.push(start.elapsed().as_nanos());
            *value += 1;
        });
        assert_eq!(*LocalExecutor::new().run_until(mutex.lock()), WORKERS * N);

        let rw = &$sync::RwLock::new(0usize);
        sample!($name, "rwlock", $round, id, times, start, {
            if id == 0 {
                let mut value = rw.write().await;
                times.push(start.elapsed().as_nanos());
                *value += 1;
            } else {
                let value = rw.read().await;
                times.push(start.elapsed().as_nanos());
                assert!(*value <= N);
            }
        });
        assert_eq!(*LocalExecutor::new().run_until(rw.read()), N);

        let sem = &Arc::new($sync::Semaphore::new(1));
        let active = &AtomicUsize::new(0);
        sample!($name, "semaphore", $round, _id, times, start, {
            let guard = grant!($grant, sem);
            times.push(start.elapsed().as_nanos());
            assert_eq!(active.fetch_add(1, Ordering::Relaxed), 0);
            assert_eq!(active.fetch_sub(1, Ordering::Relaxed), 1);
            drop(guard);
        });
    }};
}
fn main() {
    use ritsu::sync;
    use tokio::sync as tokio_sync;
    println!("engine,case,round,workers,per_worker,elapsed_ns,p50_ns,p95_ns,p99_ns,p999_ns,max_ns,worst_worker_p99_ns,allocations,bytes");
    let native_only = std::env::args().any(|a| a == "--native-only");
    for round in 0..=8 {
        for i in 0..3 {
            if native_only && (i + round) % 3 != 0 {
                continue;
            }
            match (i + round) % 3 {
                0 => suite!("ritsu", sync, ritsu, round),
                1 => suite!("tokio", tokio_sync, tokio, round),
                _ => suite!("async-lock", async_lock, arc, round),
            }
        }
    }
}
