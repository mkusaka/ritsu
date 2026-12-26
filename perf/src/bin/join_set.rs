//! Measure ordered abort and collection of pending tasks and already
//! finished sets. Build the set outside the timed region.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{Cancelled, JoinError, LocalExecutor};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, future::pending, time::Instant};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

// Preserve the former scan implementation to measure both on the same
// worker and allocator while alternating the order of each sample.
use ritsu::runtime::{AbortHandle, RemoteTask, SpawnError, Spawner};
use std::{
    future::{poll_fn, Future},
    pin::Pin,
    task::Poll,
};
use verus_memory::{Arena, Key};

struct Scan {
    spawner: Spawner,
    tasks: Arena<RemoteTask<usize>>,
    order: Vec<Key>,
}
impl Scan {
    fn spawn<F: Future<Output = usize> + Send + 'static>(
        &mut self,
        f: F,
    ) -> Result<Key, SpawnError<F>> {
        let key = self.tasks.insert(self.spawner.spawn(f)?);
        self.order.push(key);
        Ok(key)
    }
    fn abort_handle(&self, key: Key) -> Option<AbortHandle> {
        self.tasks.get(key).map(RemoteTask::abort_handle)
    }
    async fn join_next(&mut self) -> Option<(Key, Result<usize, JoinError>)> {
        if self.order.is_empty() {
            return None;
        }
        ritsu::coop::checkpoint().await;
        poll_fn(|cx| {
            for (i, key) in self.order.iter().copied().enumerate() {
                if let Poll::Ready(result) = Pin::new(self.tasks.get_mut(key).unwrap()).poll(cx) {
                    self.order.swap_remove(i);
                    self.tasks.remove(key);
                    return Poll::Ready(Some((key, result)));
                }
            }
            Poll::Pending
        })
        .await
    }
}

fn main() {
    println!("engine,round,tasks,aborted,ns,allocations,bytes");
    for n in [32usize, 256, 1024] {
        let ex = LocalExecutor::new();
        let rt = backends::inline(1, n + 1).unwrap();
        for round in 0..=8 {
            for aborted in [false, true] {
                macro_rules! sample {
                    ($engine:literal,$set:expr) => {{
                        let mut set = $set;
                        let mut keys = Vec::with_capacity(n);
                        for i in 0..n {
                            keys.push(
                                set.spawn(async move {
                                    if aborted {
                                        pending().await
                                    } else {
                                        i
                                    }
                                })
                                .unwrap(),
                            );
                        }
                        // A FIFO job serves as a completion barrier for prior polls.
                        ex.run_until(rt.spawn(async {}).unwrap()).unwrap();
                        let mut seen = vec![false; n];
                        let region = Region::new(GLOBAL);
                        let start = Instant::now();
                        ex.run_until(async {
                            for key in keys.iter().rev() {
                                if aborted {
                                    set.abort_handle(*key).unwrap().abort();
                                }
                                let (delivered, result) = set.join_next().await.unwrap();
                                if aborted {
                                    assert_eq!(delivered, *key);
                                    assert_eq!(result, Err(Cancelled.into()));
                                } else {
                                    let i = result.unwrap();
                                    assert_eq!(delivered, keys[i]);
                                    assert!(!std::mem::replace(&mut seen[i], true));
                                }
                            }
                            assert!(set.join_next().await.is_none());
                        });
                        let elapsed = start.elapsed().as_nanos();
                        let stats = region.change();
                        println!(
                            "{},{round},{n},{aborted},{elapsed},{},{}",
                            $engine, stats.allocations, stats.bytes_allocated
                        );
                    }};
                }
                let scan = || Scan {
                    spawner: rt.spawner(),
                    tasks: Arena::new(),
                    order: Vec::new(),
                };
                if round % 2 == 0 {
                    sample!("scan", scan());
                    sample!("fifo", rt.join_set());
                } else {
                    sample!("fifo", rt.join_set());
                    sample!("scan", scan());
                }
            }
        }
        rt.shutdown();
    }
}
