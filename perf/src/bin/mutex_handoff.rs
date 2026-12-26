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

fn main() {
    use ritsu::sync;
    use tokio::sync as tokio_sync;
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
