//! One worker, one producer, bounded outstanding task bodies. The same
//! controller polls both admission futures and joins in submission order.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{LocalExecutor, Runtime};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    fmt::Debug,
    future::{poll_fn, Future},
    hint::black_box,
    pin::pin,
    sync::Arc,
    time::Instant,
};
use tokio::sync::Semaphore;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const TASKS: usize = 1024;

#[inline(never)]
fn body(id: usize, work: usize) -> usize {
    let mut x = id;
    for _ in 0..work {
        x = black_box(x.wrapping_mul(1664525).wrapping_add(1013904223));
    }
    black_box(x);
    id
}

async fn batch<F, H, E>(
    name: &str,
    capacity: usize,
    work: usize,
    round: usize,
    mut spawn: impl FnMut(usize) -> F,
) where
    F: Future<Output = H>,
    H: Future<Output = Result<usize, E>>,
    E: Debug,
{
    let mut handles = Vec::with_capacity(TASKS);
    let mut waits = Vec::with_capacity(TASKS);
    let mut pending = 0usize;
    let mut retries = 0usize;
    let alloc = Region::new(GLOBAL);
    let start = Instant::now();
    for id in 0..TASKS {
        let then = Instant::now();
        let mut submission = pin!(spawn(id));
        let before = retries;
        let handle = poll_fn(|cx| {
            let result = submission.as_mut().poll(cx);
            retries += usize::from(result.is_pending());
            result
        })
        .await;
        waits.push(then.elapsed().as_nanos());
        pending += usize::from(retries != before);
        handles.push(handle);
    }
    let submitted = start.elapsed().as_nanos();
    for (id, handle) in handles.drain(..).enumerate() {
        assert_eq!(handle.await.unwrap(), id);
    }
    let elapsed = start.elapsed().as_nanos();
    let stats = alloc.change();
    waits.sort_unstable();
    println!(
        "{name},{capacity},{work},{round},{TASKS},{pending},{retries},{submitted},{elapsed},{},{},{},{},{}",
        waits[TASKS / 2],
        waits[(99 * TASKS).div_ceil(100) - 1],
        waits[TASKS - 1],
        stats.allocations,
        stats.bytes_allocated
    );
}

#[expect(
    clippy::async_yields_async,
    reason = "collect admitted handles before joining any task"
)]
fn main() {
    println!("backend,capacity,work,round,tasks,pending_submissions,pending_polls,submit_ns,total_ns,p50_ns,p99_ns,max_ns,allocations,allocated_bytes");
    let controller = LocalExecutor::new();
    for work in [0, 2048] {
        for capacity in [1, 32, TASKS] {
            for round in 0..=6 {
                let mut cases: [(&str, Option<backends::Start>); 4] = [
                    ("fixed", Some(Runtime::new)),
                    ("inline", Some(backends::inline)),
                    ("bounded", Some(|w, c| backends::bounded(w, c, 512))),
                    ("tokio", None),
                ];
                cases.rotate_left(round % 4);
                for (name, build) in cases {
                    if let Some(build) = build {
                        let runtime = build(1, capacity).unwrap();
                        let rt = &runtime;
                        controller.run_until(rt.spawn(async {}).unwrap()).unwrap();
                        controller.run_until(batch(name, capacity, work, round, |id| async move {
                            rt.spawn_wait(async move { body(id, work) }).await.unwrap()
                        }));
                        runtime.shutdown();
                    } else {
                        let runtime = tokio::runtime::Builder::new_multi_thread()
                            .worker_threads(1)
                            .build()
                            .unwrap();
                        let rt = &runtime;
                        let permits = Arc::new(Semaphore::new(capacity));
                        controller.run_until(rt.spawn(async {})).unwrap();
                        controller.run_until(batch(name, capacity, work, round, |id| {
                            let permits = permits.clone();
                            async move {
                                let held = permits.acquire_owned().await.unwrap();
                                rt.spawn(async move {
                                    let value = body(id, work);
                                    drop(held);
                                    value
                                })
                            }
                        }));
                        assert_eq!(permits.available_permits(), capacity);
                    }
                }
            }
        }
    }
}
