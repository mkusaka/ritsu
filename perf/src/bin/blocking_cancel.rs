//! Cancel one locked-out job while the worker and the only queue slot are busy.
//! No other thread allocates during the measurement. The worker is released
//! after all rounds to check that no cancelled capture ran.
use ritsu::blocking::Pool;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    hint::black_box,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    task::{Context, Waker},
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn main() {
    const N: usize = 4096;
    let pool = Pool::new(1, 1).unwrap();
    let (started, ready) = mpsc::sync_channel(0);
    let (resume, held) = mpsc::sync_channel(0);
    let first = pool
        .submit(move || {
            started.send(()).unwrap();
            held.recv().unwrap()
        })
        .unwrap();
    ready.recv().unwrap();
    let second = pool.submit(|| 17).unwrap();
    let called = Arc::new(AtomicUsize::new(0));
    let mut cx = Context::from_waker(Waker::noop());
    println!("polls,round,iterations,frame_bytes,p50_ns,p99_ns,allocations,bytes");
    for round in 0..=9 {
        for offset in 0..3 {
            let polls = (round + offset) % 3;
            let mut elapsed = Vec::with_capacity(N);
            let mut frame = 0;
            let region = Region::new(GLOBAL);
            for _ in 0..N {
                let before = Instant::now();
                {
                    let counter = called.clone();
                    let future = pool.submit_wait(move || counter.fetch_add(1, Ordering::Relaxed));
                    frame = std::mem::size_of_val(&future);
                    let mut wait = std::pin::pin!(future);
                    for _ in 0..polls {
                        assert!(black_box(wait.as_mut()).poll(&mut cx).is_pending());
                    }
                }
                elapsed.push(before.elapsed().as_nanos());
            }
            let stats = region.change();
            assert_eq!(Arc::strong_count(&called), 1);
            elapsed.sort_unstable();
            println!(
                "{polls},{round},{N},{frame},{},{},{},{}",
                elapsed[N / 2 - 1],
                elapsed[(N * 99).div_ceil(100) - 1],
                stats.allocations,
                stats.bytes_allocated
            );
        }
    }
    resume.send(()).unwrap();
    pool.shutdown();
    let ex = ritsu::LocalExecutor::new();
    ex.run_until(first).unwrap();
    assert_eq!(ex.run_until(second), Ok(17));
    assert_eq!(called.load(Ordering::Relaxed), 0);
}
