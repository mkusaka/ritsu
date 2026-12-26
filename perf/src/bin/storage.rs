//! Measure local metadata reuse including paths that must bypass the cache.
#![forbid(unsafe_code)]
use ritsu::LocalExecutor;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, future::poll_fn, task::Poll, time::Instant};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const WIDTH: usize = 128;
const BATCHES: usize = 64;

fn batch<T: 'static>(ex: &LocalExecutor, create: impl Fn(usize) -> T) {
    let tasks: Vec<_> = (0..WIDTH)
        .map(|i| {
            let value = create(i);
            ex.spawn_local(async move { std::hint::black_box(value) })
        })
        .collect();
    ex.run_until(async move {
        for task in tasks {
            std::hint::black_box(task.await.unwrap());
        }
    });
}

fn run(mode: &str, sample: usize) {
    let local = LocalExecutor::new();
    let mut region = Region::new(GLOBAL);
    let mut now = Instant::now();
    for b in 0..=BATCHES {
        if b == 1 {
            region.change_and_reset();
            now = Instant::now();
        }
        match mode {
            "fresh" => batch(&LocalExecutor::new(), |i| i),
            "mixed" if b % 2 == 0 => batch(&local, |i| i as u32),
            "warm" | "mixed" => batch(&local, |i| i),
            "large" => batch(&local, |i| [i as u8; 512]),
            "retained" => {
                let tasks: Vec<_> = (0..WIDTH)
                    .map(|_| local.spawn_local(poll_fn(|cx| Poll::Ready(cx.waker().clone()))))
                    .collect();
                local.run_until(async move {
                    for task in tasks {
                        task.await.unwrap().wake();
                    }
                });
                assert!(!local.tick());
            }
            _ => unreachable!(),
        }
    }
    let elapsed = now.elapsed().as_nanos();
    let stats = region.change();
    println!(
        "{mode},{sample},{},{},{},{elapsed}",
        WIDTH * BATCHES,
        stats.allocations,
        stats.bytes_allocated
    );
}
fn main() {
    println!("mode,sample,tasks,allocations,bytes,ns");
    for sample in 1..=10 {
        for mode in ["warm", "fresh", "mixed", "large", "retained"] {
            run(mode, sample);
        }
    }
}
