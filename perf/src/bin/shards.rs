//! Keep retirement and identity semantics identical. Vary only routing.
#![forbid(unsafe_code)]
use std::{hint::black_box, num::NonZeroUsize, sync::Barrier, thread, time::Instant};
use verus_memory::ShardedSlab;
const OPS: usize = 8192;

fn run(workers: usize, shards: usize) -> u128 {
    let pool = ShardedSlab::new(NonZeroUsize::new(shards).unwrap());
    let start = Barrier::new(workers + 1);
    let ready = Barrier::new(workers + 1);
    let done = Barrier::new(workers + 1);
    let elapsed = thread::scope(|scope| {
        for id in 0..workers {
            let (pool, ready, start, done) = (&pool, &ready, &start, &done);
            scope.spawn(move || {
                for _ in 0..64 {
                    let key = pool.insert(id, 0);
                    assert!(pool.retire(key));
                }
                ready.wait();
                start.wait();
                for i in 0..OPS {
                    let item = black_box(id * OPS + i);
                    let key = pool.insert(id, item);
                    let got = pool.with(key, |v| {
                        assert!(pool.retire(key));
                        *v
                    });
                    assert_eq!(got, Some(item));
                }
                done.wait();
            });
        }
        ready.wait();
        let clock = Instant::now();
        start.wait();
        done.wait();
        clock.elapsed().as_nanos()
    });
    assert_eq!(pool.occupied(), 0);
    elapsed
}

fn main() {
    println!("workers,round,operations,per_worker_ns,shared_ns");
    for workers in [1, 2, 4] {
        for round in 0..10 {
            let one = || run(workers, 1);
            let many = || run(workers, workers);
            let (a, b) = if round % 2 == 0 {
                (many(), one())
            } else {
                let b = one();
                (many(), b)
            };
            println!("{workers},{round},{},{a},{b}", workers * OPS);
        }
    }
}
