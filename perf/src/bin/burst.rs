//! Sample live bytes at phase boundaries. No tracking allocations in the window.
#![forbid(unsafe_code)]
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box, time::Instant};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 128;
macro_rules! measure {
    ($name:literal, $make:expr, $sample:expr) => {{
        let mut handles = Vec::with_capacity(N);
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        let ex = $make;
        let setup = region.change();
        for i in 0..N {
            handles.push(ex.spawn_local(async move { black_box(i) }));
        }
        let submitted = region.change();
        assert!(ex.tick());
        let first = start.elapsed().as_nanos();
        for i in 1..N {
            assert!(ex.tick(), "task {i}");
        }
        let polled = region.change();
        for (i, task) in handles.drain(..).enumerate() {
            assert_eq!(ex.run_until(task), Ok(i));
        }
        let done = start.elapsed().as_nanos();
        let joined = region.change();
        drop(ex);
        let end = region.change();
        assert_eq!(end.bytes_allocated, end.bytes_deallocated);
        let peak = [setup, submitted, polled, joined, end]
            .into_iter()
            .map(|s| s.bytes_allocated - s.bytes_deallocated)
            .max()
            .unwrap();
        let spawn = submitted.allocations - setup.allocations;
        if $name == "reserved" {
            assert_eq!(spawn, N);
            assert_eq!(end.reallocations, 0);
        }
        println!(
            "{},{},{},{},{},{},{peak},{first},{done}",
            $name, $sample, spawn, end.allocations, end.reallocations, end.bytes_allocated
        );
    }};
}
fn main() {
    println!("case,sample,spawn_allocations,total_allocations,total_reallocations,total_bytes,sampled_live_peak,first_poll_done_ns,join_done_ns");
    for i in 0..12 {
        measure!("reference", ritsu::LocalExecutor::new(), i);
        measure!("reserved", ritsu::compact::Executor::with_capacity(N), i);
        measure!("unreserved", ritsu::compact::Executor::default(), i);
    }
}
