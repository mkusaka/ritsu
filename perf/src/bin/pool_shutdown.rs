//! Cold one-job lifecycle with a common awaiting executor. Alternate order.
#![forbid(unsafe_code)]
use ritsu::{blocking::Pool, LocalExecutor};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box, time::Instant};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn main() {
    let ex = LocalExecutor::new();
    println!("engine,sample,elapsed_ns,allocations,bytes");
    for sample in 0..=100 {
        for offset in 0..3 {
            let engine = ["ritsu", "ritsu_drain", "tokio"][(sample + offset) % 3];
            let region = Region::new(GLOBAL);
            let start = Instant::now();
            let work = move || black_box(sample) ^ 17;
            let result = if engine == "tokio" {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .max_blocking_threads(1)
                    .build()
                    .unwrap();
                let result = ex.run_until(rt.spawn_blocking(work)).unwrap();
                drop(rt);
                result
            } else {
                let pool = Pool::new(1, 1).unwrap();
                let result = ex.run_until(pool.submit(work).unwrap()).unwrap();
                if engine == "ritsu_drain" {
                    ex.run_until(pool.drain()).unwrap();
                }
                pool.shutdown();
                result
            };
            let ns = start.elapsed().as_nanos();
            let stats = region.change();
            assert_eq!(result, sample ^ 17);
            if sample != 0 {
                println!(
                    "{engine},{sample},{ns},{},{}",
                    stats.allocations, stats.bytes_allocated
                );
            }
        }
    }
}
