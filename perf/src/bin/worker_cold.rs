//! End-to-end allocator counts through worker creation, a first task
//! per worker, validated joins and shutdown. No running threads remain
//! from previous samples.
use ritsu::{LocalExecutor, Runtime};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::alloc::System;
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
fn main() {
    println!("backend,workers,capacity,round,allocations,allocated,freed");
    for workers in [1, 4] {
        for capacity in [1, 64, 1024] {
            for round in 0..=6 {
                for (kind, build) in [
                    (
                        "atomic",
                        Runtime::with_atomic_stealing as fn(usize, usize) -> _,
                    ),
                    ("inline", Runtime::with_inline_tasks),
                ] {
                    let sample = Region::new(GLOBAL);
                    {
                        let rt = build(workers, capacity).unwrap();
                        let spawner = rt.spawner();
                        let ex = LocalExecutor::new();
                        for worker in 0..workers {
                            let task = spawner.spawn_on(worker, async move { worker }).unwrap();
                            assert_eq!(ex.run_until(task), Ok(worker));
                        }
                        rt.shutdown();
                    }
                    let stats = sample.change();
                    println!(
                        "{kind},{workers},{capacity},{round},{},{},{}",
                        stats.allocations, stats.bytes_allocated, stats.bytes_deallocated
                    );
                }
            }
        }
    }
}
