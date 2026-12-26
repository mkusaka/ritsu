//! Count setup through thread join, including the workers' allocations.
#![forbid(unsafe_code)]
use ritsu::files::{Driver, Policy};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, time::Instant};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn main() {
    println!("workers,sample,allocations,bytes,elapsed_ns");
    for count in [1, 4] {
        for sample in 0..101 {
            let start = Instant::now();
            let region = Region::new(GLOBAL);
            let driver = Driver::new(Policy::Blocking, count).unwrap();
            driver.shutdown().unwrap();
            let stats = region.change();
            let ns = start.elapsed().as_nanos();
            if sample > 0 {
                println!(
                    "{count},{sample},{},{},{ns}",
                    stats.allocations, stats.bytes_allocated
                );
            }
        }
    }
}
