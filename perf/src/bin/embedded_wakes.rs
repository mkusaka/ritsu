//! Count submission through owner poll and result collection, excluding
//! startup. The reuse mode drops each cloned waker before returning Ready.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::LocalExecutor;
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

fn sample<const SIZE: usize, const OUT: usize, const RETAIN: bool>(
    round: usize,
    limit: usize,
    sweep: bool,
) {
    let (layout, rt) = match limit {
        0 => ("separate", backends::slots(1, N)),
        usize::MAX => ("embedded", backends::embedded(1, N)),
        _ => ("bounded", backends::bounded(1, N, limit)),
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
                let signal = cx.waker().clone();
                let waker = if RETAIN {
                    signal
                } else {
                    drop(black_box(signal));
                    Waker::noop().clone()
                };
                Poll::Ready((id, waker, [id as u8; OUT]))
            }))
            .unwrap(),
        );
    }
    for (expected, job) in jobs.drain(..).enumerate() {
        let (id, waker, output) = ex.run_until(job).unwrap();
        assert_eq!(id, expected);
        assert_eq!(black_box(output), [expected as u8; OUT]);
        wakes.push(waker);
    }
    let ns = start.elapsed().as_nanos();
    let sample = region.change();
    let embedded = sample.allocations == N;
    if limit == usize::MAX || (limit == 512 && SIZE == 0 && OUT == 0) {
        assert!(embedded);
    }
    if !RETAIN {
        assert!((N..=2 * N).contains(&sample.allocations));
    } else if embedded {
        assert!(SIZE + OUT < limit);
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
    if !RETAIN {
        assert_eq!(stale.bytes_deallocated, 0);
        println!(
            "{limit},{OUT},{SIZE},{round},{N},{},{},{ns}",
            sample.allocations, sample.bytes_allocated
        );
        return;
    }
    if sweep {
        let layout = if embedded { "embedded" } else { "separate" };
        println!(
            "{limit},{OUT},{layout},{SIZE},{round},{N},{},{},{},{ns}",
            sample.allocations, sample.bytes_allocated, stale.bytes_deallocated
        );
        return;
    }
    println!(
        "{layout},{SIZE},{round},{N},{},{},{},{ns}",
        sample.allocations, sample.bytes_allocated, stale.bytes_deallocated
    );
}
fn sweep<const RETAIN: bool>() {
    if RETAIN {
        println!("limit,output,layout,capture,round,tasks,allocations,bytes,escaped_bytes,ns");
    } else {
        println!("limit,output,capture,round,tasks,allocations,bytes,ns");
    }
    for round in 0..=10 {
        let mut limits = [0, 128, 256, 512, 1024, 2048, 4096, usize::MAX];
        let count = limits.len();
        limits.rotate_left(round % count);
        for limit in limits {
            sample::<0, 0, RETAIN>(round, limit, true);
            sample::<64, 0, RETAIN>(round, limit, true);
            sample::<128, 0, RETAIN>(round, limit, true);
            sample::<256, 0, RETAIN>(round, limit, true);
            sample::<512, 0, RETAIN>(round, limit, true);
            sample::<1024, 0, RETAIN>(round, limit, true);
            sample::<2048, 0, RETAIN>(round, limit, true);
            sample::<4096, 0, RETAIN>(round, limit, true);
            sample::<0, 256, RETAIN>(round, limit, true);
            sample::<0, 4096, RETAIN>(round, limit, true);
        }
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--sweep") => return sweep::<true>(),
        Some("--reuse") => return sweep::<false>(),
        Some(_) => panic!("expected --reuse or --sweep"),
        None => {}
    }
    println!("layout,capture,round,tasks,allocations,bytes,escaped_bytes,ns");
    for round in 0..=10 {
        let mut limits = [0, 512, usize::MAX];
        limits.rotate_left(round % 3);
        for limit in limits {
            sample::<0, 0, true>(round, limit, false);
            sample::<4096, 0, true>(round, limit, false);
        }
    }
}
