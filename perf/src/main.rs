//! Compare single-owner execution with the same batch and poll behavior.
#![forbid(unsafe_code)]
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    collections::VecDeque,
    future::poll_fn,
    sync::{Arc, Mutex},
    task::Poll,
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const WIDTH: usize = 128;
const BATCHES: usize = 128;

async fn work(id: usize, measure: bool) -> (usize, u64) {
    if !measure {
        return (std::hint::black_box(id), 0);
    }
    let mut start: Option<Instant> = None;
    let elapsed = poll_fn(|cx| {
        if let Some(t) = start {
            return Poll::Ready(t.elapsed().as_nanos() as u64);
        }
        start = Some(Instant::now());
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
    (id, elapsed)
}

fn sample(name: &str, measure: bool, iteration: usize, mut batch: impl FnMut(&mut Vec<u64>)) {
    let mut times = Vec::with_capacity(WIDTH * BATCHES);
    let region = Region::new(GLOBAL);
    let start = Instant::now();
    for _ in 0..BATCHES {
        batch(&mut times);
    }
    let ns = start.elapsed().as_nanos();
    let allocs = region.change().allocations;
    assert_eq!(times.len(), WIDTH * BATCHES);
    if iteration == 0 {
        return;
    }
    times.sort_unstable();
    let q = |p: usize| times[(times.len() * p).div_ceil(1000) - 1];
    let kind = if measure { "yield" } else { "ready" };
    println!(
        "{name},{kind},{iteration},{},{ns},{allocs},{},{},{},{}",
        times.len(),
        times.len() as u128 * 1_000_000_000 / ns,
        q(500),
        q(990),
        q(999)
    );
}

fn main() {
    let ritsu = ritsu::LocalExecutor::new();
    let smol = smol::LocalExecutor::new();
    let tokio = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    let ready = Arc::new(Mutex::new(VecDeque::<async_task::Runnable>::new()));
    println!("engine,workload,sample,tasks,ns,allocations,tasks_per_s,p50_ns,p99_ns,p999_ns");
    for measure in [false, true] {
        for iteration in 0..=10 {
            for k in 0..4 {
                match (k + iteration) % 4 {
                    0 => sample("ritsu", measure, iteration, |times| {
                        let tasks: Vec<_> = (0..WIDTH)
                            .map(|i| ritsu.spawn_local(work(i, measure)))
                            .collect();
                        ritsu.run_until(async {
                            for (i, t) in tasks.into_iter().enumerate() {
                                let (id, ns) = t.await.unwrap();
                                assert_eq!(id, i);
                                times.push(ns);
                            }
                        });
                    }),
                    1 => sample("smol", measure, iteration, |times| {
                        let tasks: Vec<_> =
                            (0..WIDTH).map(|i| smol.spawn(work(i, measure))).collect();
                        smol::block_on(smol.run(async {
                            for (i, t) in tasks.into_iter().enumerate() {
                                let (id, ns) = t.await;
                                assert_eq!(id, i);
                                times.push(ns);
                            }
                        }));
                    }),
                    2 => sample("tokio", measure, iteration, |times| {
                        let tasks: Vec<_> = (0..WIDTH)
                            .map(|i| local.spawn_local(work(i, measure)))
                            .collect();
                        local.block_on(&tokio, async {
                            for (i, t) in tasks.into_iter().enumerate() {
                                let (id, ns) = t.await.unwrap();
                                assert_eq!(id, i);
                                times.push(ns);
                            }
                        });
                    }),
                    _ => sample("async-task", measure, iteration, |times| {
                        let tasks: Vec<_> = (0..WIDTH)
                            .map(|i| {
                                let queue = ready.clone();
                                let (r, t) = async_task::spawn_local(work(i, measure), move |r| {
                                    queue.lock().unwrap().push_back(r)
                                });
                                r.schedule();
                                t
                            })
                            .collect();
                        loop {
                            let next = ready.lock().unwrap().pop_front();
                            let Some(r) = next else { break };
                            r.run();
                        }
                        smol::block_on(async {
                            for (i, t) in tasks.into_iter().enumerate() {
                                let (id, ns) = t.await;
                                assert_eq!(id, i);
                                times.push(ns);
                            }
                        });
                    }),
                }
            }
        }
    }
}
