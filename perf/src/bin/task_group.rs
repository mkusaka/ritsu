//! Measure ordered collection of already finished children. Use the same
//! parent poller and a cooperative checkpoint per result in each case.
use ritsu::{coop::checkpoint, LocalExecutor, Runtime};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, future::Future, time::Instant};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn sample<E>(
    engine: &str,
    round: usize,
    n: usize,
    parent: &LocalExecutor,
    work: impl Future<Output = Vec<Result<usize, E>>>,
) {
    let window = Region::new(GLOBAL);
    let start = Instant::now();
    let results = parent.run_until(work);
    let elapsed = start.elapsed().as_nanos();
    let stats = window.change();
    assert_eq!(results.len(), n);
    for (id, result) in results.into_iter().enumerate() {
        assert_eq!(result.ok(), Some(id));
    }
    println!(
        "{engine},{round},{n},{elapsed},{},{}",
        stats.allocations, stats.bytes_allocated
    );
}
fn main() {
    let parent = LocalExecutor::new();
    let tokio = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let smol = smol::Executor::new();
    println!("engine,round,tasks,ns,allocations,bytes");
    for n in [32, 256, 1024] {
        let rt = Runtime::new(1, n + 1).unwrap();
        for round in 0..=12 {
            for index in 0..4 {
                match (index + round) % 4 {
                    0 => {
                        let mut group = rt.group();
                        for i in 0..n {
                            group.spawn(async move { i }).unwrap();
                        }
                        parent.run_until(rt.spawn(async {}).unwrap()).unwrap();
                        sample("group", round, n, &parent, group.join_all());
                    }
                    1 => {
                        let handles: Vec<_> = (0..n)
                            .map(|i| rt.spawn(async move { i }).unwrap())
                            .collect();
                        parent.run_until(rt.spawn(async {}).unwrap()).unwrap();
                        sample("handles", round, n, &parent, async move {
                            let mut out = Vec::with_capacity(n);
                            for handle in handles {
                                checkpoint().await;
                                out.push(handle.await);
                            }
                            out
                        });
                    }
                    2 => {
                        let handles: Vec<_> =
                            (0..n).map(|i| tokio.spawn(async move { i })).collect();
                        tokio.block_on(async {
                            while !handles.iter().all(|h| h.is_finished()) {
                                tokio::task::yield_now().await;
                            }
                        });
                        sample("tokio", round, n, &parent, async move {
                            let mut out = Vec::with_capacity(n);
                            for handle in handles {
                                checkpoint().await;
                                out.push(handle.await);
                            }
                            out
                        });
                    }
                    _ => {
                        let handles: Vec<_> =
                            (0..n).map(|i| smol.spawn(async move { i })).collect();
                        while smol.try_tick() {}
                        sample("smol", round, n, &parent, async move {
                            let mut out = Vec::with_capacity(n);
                            for handle in handles {
                                checkpoint().await;
                                out.push(Ok::<_, ritsu::Cancelled>(handle.await));
                            }
                            out
                        });
                    }
                }
            }
        }
    }
}
