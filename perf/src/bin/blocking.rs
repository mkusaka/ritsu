//! Warm, sequential offloads. Keep the awaiting executor identical.
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box, time::Instant};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
fn main() {
    let pool = ritsu::blocking::Pool::new(1, 1).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let ex = ritsu::LocalExecutor::new();
    println!("backend,round,jobs,ns_total,p50_ns,p99_ns,allocations,bytes");
    for round in 0..=9 {
        for i in 0..3 {
            let backend = ["ritsu", "tokio", "smol"][(round + i) % 3];
            let mut times = Vec::with_capacity(2048);
            let region = Region::new(GLOBAL);
            let start = Instant::now();
            for n in 0..2048 {
                let work = move || black_box(n) ^ 123;
                let before = Instant::now();
                let v = match backend {
                    "ritsu" => ex.run_until(pool.submit(work).unwrap()).unwrap(),
                    "tokio" => ex.run_until(rt.spawn_blocking(work)).unwrap(),
                    _ => ex.run_until(smol::unblock(work)),
                };
                times.push(before.elapsed().as_nanos());
                assert_eq!(v, n ^ 123);
            }
            let total = start.elapsed().as_nanos();
            let stats = region.change();
            times.sort_unstable();
            println!(
                "{backend},{round},2048,{total},{},{},{},{}",
                times[1023], times[2027], stats.allocations, stats.bytes_allocated
            );
        }
    }
    pool.shutdown();
}
