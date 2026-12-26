//! Measure an occupied slot only after warmup. The ready payload must be nonzero.
use ritsu::ticket_executor::TicketExecutor;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box, time::Instant};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 32768;
fn main() {
    println!("round,tasks,allocations,bytes,ns");
    let mut ex = TicketExecutor::with_capacity(1);
    for round in 0..=10 {
        let sample = Region::new(GLOBAL);
        let start = Instant::now();
        for n in 0..N {
            let task = ex
                .try_spawn(async move {
                    black_box(n);
                })
                .ok()
                .unwrap();
            drop(task);
            assert!(ex.try_tick());
        }
        let ns = start.elapsed().as_nanos();
        let stats = sample.change();
        assert_eq!(stats.allocations, N + usize::from(round == 0));
        println!(
            "{round},{N},{},{},{ns}",
            stats.allocations, stats.bytes_allocated
        );
    }
}
