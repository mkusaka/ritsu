//! Pending timer registration, refresh with the same observer, and
//! cancellation. Expiration and OS wake latency are outside this window.
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    pin::Pin,
    task::{Context, Waker},
    time::{Duration, Instant},
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn sample<T: Future + Unpin>(
    engine: &str,
    round: usize,
    count: usize,
    make: impl Fn(Instant) -> T,
) {
    let mut timers = Vec::with_capacity(count);
    let due = Instant::now() + Duration::from_secs(3600);
    let mut cx = Context::from_waker(Waker::noop());
    let mut region = Region::new(GLOBAL);
    let start = Instant::now();
    for _ in 0..count {
        let mut timer = make(due);
        assert!(Pin::new(&mut timer).poll(&mut cx).is_pending());
        timers.push(timer);
    }
    let insert = start.elapsed().as_nanos();
    let a = region.change_and_reset();
    let start = Instant::now();
    for timer in &mut timers {
        assert!(Pin::new(timer).poll(&mut cx).is_pending());
    }
    let refresh = start.elapsed().as_nanos();
    let b = region.change_and_reset();
    let start = Instant::now();
    while let Some(timer) = timers.pop() {
        drop(timer);
    }
    let cancel = start.elapsed().as_nanos();
    let c = region.change();
    for (phase, ns, stats) in [
        ("register", insert, a),
        ("refresh", refresh, b),
        ("cancel", cancel, c),
    ] {
        println!(
            "{engine},{round},{count},{phase},{ns},{},{}",
            stats.allocations, stats.bytes_allocated
        );
    }
}

fn main() {
    println!("engine,round,count,phase,ns,allocations,bytes");
    for count in [64, 1024] {
        for round in 0..=12 {
            for i in 0..2 {
                if (round + i) % 2 == 0 {
                    sample("ritsu", round, count, ritsu::time::Timer::at);
                } else {
                    sample("smol", round, count, smol::Timer::at);
                }
            }
        }
    }
}
