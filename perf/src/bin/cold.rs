//! Phase-local counts. Do not include formatting, user allocations or runtime setup in spawn.
#![forbid(unsafe_code)]
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

macro_rules! probe {
    ($name:literal,$setup:expr,$sample:expr) => {{
        let mut region = Region::new(GLOBAL);
        let ex = $setup;
        let setup = region.change_and_reset();
        let task = ex.spawn_local(async move { black_box(42usize) });
        let spawn = region.change_and_reset();
        assert!(ex.tick());
        let poll = region.change_and_reset();
        assert_eq!(ex.run_until(task), Ok(42));
        let join = region.change_and_reset();
        drop(ex);
        let close = region.change();
        for (phase, stats) in [
            ("setup", setup),
            ("spawn", spawn),
            ("poll", poll),
            ("join", join),
            ("close", close),
        ] {
            println!(
                "{},{},{phase},{},{},{},{}",
                $name,
                $sample,
                stats.allocations,
                stats.deallocations,
                stats.bytes_allocated,
                stats.bytes_deallocated
            );
        }
        if $name == "compact" {
            assert_eq!(spawn.allocations, 1);
        }
    }};
}
fn main() {
    println!("executor,sample,phase,allocations,deallocations,bytes_allocated,bytes_deallocated");
    for i in 0..10 {
        probe!("reference", ritsu::LocalExecutor::new(), i);
        probe!("compact", ritsu::compact::Executor::with_capacity(1), i);
        probe!("unreserved", ritsu::compact::Executor::default(), i);
    }
}
