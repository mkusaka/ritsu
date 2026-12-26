//! Count submission through owner poll and result collection, excluding
//! startup, then retain every waker until after shutdown.
use ritsu::{LocalExecutor, Runtime};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::poll_fn,
    hint::black_box,
    task::{Poll, Waker},
    time::Instant,
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 256;

fn sample<const SIZE: usize>(round: usize, limit: usize) {
    let (layout, rt) = match limit {
        0 => ("separate", Runtime::with_atomic_slots(1, N)),
        usize::MAX => ("embedded", Runtime::with_embedded_wakes(1, N)),
        _ => ("bounded", Runtime::with_bounded_wakes(1, N, limit)),
    };
    let rt = rt.unwrap();
    let ex = LocalExecutor::new();
    ex.run_until(rt.spawn(async {}).unwrap()).unwrap();
    let mut jobs = Vec::with_capacity(N);
    let mut wakes = Vec::<Waker>::with_capacity(N);
    let region = Region::new(GLOBAL);
    let start = Instant::now();
    for id in 0..N {
        let payload = [id as u8; SIZE];
        jobs.push(
            rt.spawn(poll_fn(move |cx| {
                black_box(&payload);
                Poll::Ready((id, cx.waker().clone()))
            }))
            .unwrap(),
        );
    }
    for (expected, job) in jobs.drain(..).enumerate() {
        let (id, waker) = ex.run_until(job).unwrap();
        assert_eq!(id, expected);
        wakes.push(waker);
    }
    let ns = start.elapsed().as_nanos();
    let sample = region.change();
    if limit == usize::MAX || (limit == 512 && SIZE == 0) {
        assert_eq!(sample.allocations, N);
    } else {
        // At most one spare signal, from the startup barrier.
        assert!((2 * N - 1..=2 * N).contains(&sample.allocations));
    }
    rt.shutdown();
    let after = Region::new(GLOBAL);
    for w in wakes.drain(..) {
        w.wake();
    }
    let stale = after.change();
    println!(
        "{layout},{SIZE},{round},{N},{},{},{},{ns}",
        sample.allocations, sample.bytes_allocated, stale.bytes_deallocated
    );
}
fn main() {
    println!("layout,capture,round,tasks,allocations,bytes,escaped_bytes,ns");
    for round in 0..=10 {
        let mut limits = [0, 512, usize::MAX];
        limits.rotate_left(round % 3);
        for limit in limits {
            sample::<0>(round, limit);
            sample::<4096>(round, limit);
        }
    }
}
