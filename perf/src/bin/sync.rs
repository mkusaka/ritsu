//! Matched immediate-operation batches. The same driver polls both implementations.
use ritsu::LocalExecutor;
use std::{hint::black_box, time::Instant};
const N: usize = 100_000;
macro_rules! measure {
    ($engine:literal,$kind:literal,$round:expr,$body:block) => {{
        let start = Instant::now();
        let sum: usize = $body;
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(sum, N * (N - 1) / 2);
        println!("{},{},{},{},{}", $engine, $kind, $round, N, elapsed);
    }};
}
macro_rules! suite {
    ($name:literal,$locks:ident,$acquire:ident,$channel:ident,$round:expr,$ex:expr) => {{
        let mutex = $locks::Mutex::new(0usize);
        measure!($name, "mutex", $round, {
            $ex.run_until(async {
                let mut sum = 0;
                for i in 0..N {
                    let mut guard = mutex.lock().await;
                    *guard = black_box(i);
                    sum += black_box(*guard);
                }
                sum
            })
        });
        let rw = $locks::RwLock::new(0usize);
        measure!($name, "rwlock", $round, {
            $ex.run_until(async {
                let mut sum = 0;
                for i in 0..N {
                    *rw.write().await = black_box(i);
                    sum += black_box(*rw.read().await);
                }
                sum
            })
        });
        let reader = rw.try_read().unwrap();
        measure!($name, "try_write_blocked", $round, {
            let mut sum = 0;
            for i in 0..N {
                assert!(black_box(rw.try_write()).is_none());
                sum += black_box(i);
            }
            sum
        });
        drop(reader);
        measure!($name, "try_write", $round, {
            let mut sum = 0;
            for i in 0..N {
                let mut guard = rw.try_write().unwrap();
                *guard = black_box(i);
                sum += black_box(*guard);
            }
            sum
        });
        let sem = std::sync::Arc::new($locks::Semaphore::new(1));
        measure!($name, "semaphore", $round, {
            $ex.run_until(async {
                let mut sum = 0;
                for i in 0..N {
                    let guard = sem.$acquire().await;
                    sum += black_box(i);
                    drop(guard);
                }
                sum
            })
        });
        let (tx, rx) = $channel::bounded(64);
        measure!($name, "channel", $round, {
            let mut sum = 0;
            for i in 0..N {
                tx.try_send(black_box(i)).unwrap();
                sum += black_box(rx.try_recv().unwrap());
            }
            sum
        });
        measure!($name, "async_channel", $round, {
            $ex.run_until(async {
                let mut sum = 0;
                for i in 0..N {
                    tx.send(black_box(i)).await.unwrap();
                    sum += black_box(rx.recv().await.unwrap());
                }
                sum
            })
        });
    }};
}
fn main() {
    use ritsu::{channel, sync};
    let ex = LocalExecutor::new();
    println!("engine,case,round,iterations,elapsed_ns");
    for round in 0..8 {
        for earlier in [true, false] {
            if (round % 2 == 0) == earlier {
                suite!("ritsu", sync, acquire, channel, round, ex);
            } else {
                suite!("adapter", async_lock, acquire_arc, async_channel, round, ex);
            }
        }
    }
}
