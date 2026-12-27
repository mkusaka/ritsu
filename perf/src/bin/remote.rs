//! Measure admission while a single worker is stalled before it can install jobs.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{runtime::AbortHandle, LocalExecutor, Runtime};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    hint::black_box,
    sync::{Arc, Barrier},
    time::Instant,
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 256;

fn main() {
    println!("backend,round,phase,tasks,allocations,bytes,ns");
    run("separate", backends::ticket(1, N + 1).unwrap(), 2);
    run("inline", backends::inline(1, N + 1).unwrap(), 1);
    run("atomic", backends::atomic(1, N + 1).unwrap(), 1);
}
fn run(backend: &str, rt: Runtime, expected: usize) {
    let local = LocalExecutor::new();
    for round in 0..=10 {
        let mut jobs = Vec::with_capacity(N);
        let mut handles: Vec<AbortHandle> = Vec::with_capacity(N);
        let gate = Arc::new(Barrier::new(2));
        let other = gate.clone();
        let held = rt
            .spawn(async move {
                other.wait();
                other.wait();
            })
            .unwrap();
        gate.wait();
        let mut sample = Region::new(GLOBAL);
        let start = Instant::now();
        for id in 0..N {
            jobs.push(rt.spawn(async move { black_box(id) }).unwrap());
        }
        let elapsed = start.elapsed().as_nanos();
        let spawn = sample.change_and_reset();
        let start = Instant::now();
        for job in &jobs {
            handles.push(job.abort_handle());
        }
        let split = start.elapsed().as_nanos();
        let abort = sample.change();
        gate.wait();
        local.run_until(held).unwrap();
        for (id, job) in jobs.into_iter().enumerate() {
            assert_eq!(local.run_until(job), Ok(id));
        }
        drop(handles);
        // The worker cannot install jobs inside either measured window. The
        // atomic inbox allocates its seats during the first round.
        if round > 0 {
            assert_eq!(spawn.allocations, expected * N);
        }
        assert_eq!(abort.allocations, 0);
        for (name, stats, ns) in [("submit", spawn, elapsed), ("split", abort, split)] {
            println!(
                "{backend},{round},{name},{N},{},{},{ns}",
                stats.allocations, stats.bytes_allocated
            );
        }
    }
    rt.shutdown();
}
