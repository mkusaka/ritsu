//! Bounded ticket pool. Separate rejection and steady batch throughput.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{runtime::SpawnErrorKind, LocalExecutor};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, future::pending, hint::black_box, time::Instant};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 128;
const BATCHES: usize = 128;
fn main() {
    let rt = backends::ticket(1, N).unwrap();
    let ex = LocalExecutor::new();
    let held: Vec<_> = (0..N).map(|_| rt.spawn(pending::<()>()).unwrap()).collect();
    let marker = rt.spawner();
    // A single owner never steals from itself. Fill the remaining positions
    // and wait for admission of all of them before measuring rejection.
    let mut jobs = Vec::with_capacity(N);
    for task in held {
        task.abort();
        let _ = ex.run_until(task);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    for _ in 0..N {
        let tx = tx.clone();
        jobs.push(
            marker
                .spawn_on(0, async move {
                    tx.send(()).unwrap();
                    pending::<usize>().await
                })
                .unwrap(),
        );
    }
    for _ in 0..N {
        rx.recv().unwrap();
    }
    let stats = Region::new(GLOBAL);
    for _ in 0..4096 {
        assert!(matches!(
            marker.spawn_on(0, async {}),
            Err(e) if e.kind() == SpawnErrorKind::Full
        ));
    }
    let rejected = stats.change();
    assert_eq!(rejected.allocations, 0);
    for task in jobs.drain(..) {
        task.abort();
        let _ = ex.run_until(task);
    }
    println!("round,tasks,ns,rejection_allocations");
    for round in 0..11 {
        let start = Instant::now();
        for _ in 0..BATCHES {
            for id in 0..N {
                jobs.push(marker.spawn_on(0, async move { black_box(id) }).unwrap());
            }
            for (id, task) in jobs.drain(..).enumerate() {
                assert_eq!(ex.run_until(task), Ok(id));
            }
        }
        println!(
            "{round},{},{},{}",
            N * BATCHES,
            start.elapsed().as_nanos(),
            rejected.allocations
        );
    }
    rt.shutdown();
}
