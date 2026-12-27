//! One selected waiter, with optional spurious polls before release.
//! Poll directly so scheduler and OS wake latency are outside the sample.
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const ITERATIONS: usize = 100_000;

struct Observer(AtomicUsize);
impl Wake for Observer {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

macro_rules! sample {
    ($engine:literal, $module:ident, $round:expr, $extra:expr, $replace:expr) => {{
        let lock = $module::Mutex::new(0usize);
        let observer = Arc::new(Observer(AtomicUsize::new(0)));
        let waker = Waker::from(observer.clone());
        let mut cx = Context::from_waker(&waker);
        let alternate = Waker::from(Arc::new(Observer(AtomicUsize::new(0))));
        let mut first = Context::from_waker(if $replace { &alternate } else { &waker });
        let mut guard = lock.try_lock().unwrap();
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let mut waiter = pin!(lock.lock());
            assert!(waiter.as_mut().poll(&mut first).is_pending());
            for _ in 0..$extra {
                assert!(waiter.as_mut().poll(&mut cx).is_pending());
            }
            drop(guard);
            let Poll::Ready(next) = waiter.as_mut().poll(&mut cx) else {
                panic!("waiter failed to acquire after release");
            };
            guard = next;
            *guard += 1;
        }
        let ns = start.elapsed().as_nanos();
        let stats = region.change();
        assert_eq!(*guard, ITERATIONS);
        assert_eq!(observer.0.load(Ordering::Relaxed), ITERATIONS);
        println!(
            "{},{},{},{},{},{},{},{}",
            $engine,
            $round,
            $extra,
            $replace,
            ITERATIONS,
            ns,
            stats.allocations,
            stats.bytes_allocated
        );
    }};
}

// A writer waits behind two readers. The second poll replaces its waker
// after one reader retires. Optionally withdraw an earlier writer first.
// Count all wakes, including any delivered to a superseded observer.
macro_rules! writer_sample {
    ($engine:literal, $module:ident, $round:expr, $cancel:expr) => {{
        let lock = $module::RwLock::new(0usize);
        let hits = Arc::new(Observer(AtomicUsize::new(0)));
        let old = Arc::new(Observer(AtomicUsize::new(0)));
        let current = Waker::from(hits.clone());
        let prior = Waker::from(old.clone());
        let mut first = Context::from_waker(&prior);
        let mut cx = Context::from_waker(&current);
        let mut times = Vec::with_capacity(ITERATIONS);
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let begin = Instant::now();
            {
                let one = lock.try_read().unwrap();
                let two = lock.try_read().unwrap();
                if $cancel {
                    let mut cancelled = pin!(lock.write());
                    assert!(cancelled.as_mut().poll(&mut first).is_pending());
                }
                let mut writer = pin!(lock.write());
                assert!(writer.as_mut().poll(&mut first).is_pending());
                drop(one);
                assert!(writer.as_mut().poll(&mut cx).is_pending());
                drop(two);
                let Poll::Ready(mut owned) = writer.as_mut().poll(&mut cx) else {
                    panic!("writer did not acquire after both readers retired");
                };
                *owned += 1;
            }
            times.push(begin.elapsed().as_nanos() as u64);
        }
        let elapsed = start.elapsed().as_nanos();
        let stats = region.change();
        assert_eq!(*lock.try_read().unwrap(), ITERATIONS);
        let delivered = hits.0.load(Ordering::Relaxed);
        assert!(delivered >= ITERATIONS);
        times.sort_unstable();
        println!(
            "{},{},{},{},{},{},{},{},{},{},{}",
            $engine,
            $round,
            $cancel,
            ITERATIONS,
            elapsed,
            times[ITERATIONS / 2],
            times[ITERATIONS * 99 / 100],
            stats.allocations,
            stats.bytes_allocated,
            delivered,
            old.0.load(Ordering::Relaxed)
        );
    }};
}

fn writer_handoff() {
    use ritsu::sync;
    use tokio::sync as tokio_sync;
    println!("engine,round,cancel,handoffs,elapsed_ns,p50_ns,p99_ns,allocations,bytes,wakes,prior");
    for round in 0..=8 {
        for cancel in [false, true] {
            for i in 0..3 {
                match (round + i) % 3 {
                    0 => writer_sample!("ritsu", sync, round, cancel),
                    1 => writer_sample!("tokio", tokio_sync, round, cancel),
                    _ => writer_sample!("async-lock", async_lock, round, cancel),
                }
            }
        }
    }
}

fn main() {
    use ritsu::sync;
    use tokio::sync as tokio_sync;
    if std::env::args().any(|arg| arg == "--writer") {
        writer_handoff();
        return;
    }
    println!("engine,round,extra_polls,replace,handoffs,elapsed_ns,allocations,bytes");
    let native_only = std::env::args().any(|a| a == "--native-only");
    let requested = std::env::var("RITSU_MUTEX_CASE").ok();
    for round in 0..=8 {
        for (name, extra, replace) in [
            ("plain", 0, false),
            ("once", 1, false),
            ("repeat", 4, false),
            ("replace", 1, true),
        ] {
            if requested.as_deref().is_some_and(|s| s != name) {
                continue;
            }
            for i in 0..3 {
                if native_only && (round + i) % 3 != 0 {
                    continue;
                }
                match (round + i) % 3 {
                    0 => sample!("ritsu", sync, round, extra, replace),
                    1 => sample!("tokio", tokio_sync, round, extra, replace),
                    _ => sample!("async-lock", async_lock, round, extra, replace),
                }
            }
        }
    }
}
