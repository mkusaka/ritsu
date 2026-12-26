//! Matched asynchronous MPSC transfer with an independent driver on each thread.
//! Time from the last start barrier to the last validated receive, excluding joins.
use ritsu::{channel, LocalExecutor};
use std::{sync::Barrier, thread, time::Instant};
const PRODUCERS: usize = 4;
const COUNT: usize = 25_000;
const CAPACITY: usize = 64;

macro_rules! sample {
    ($channel:ident,$round:expr) => {{
        let (tx, rx) = $channel::bounded::<(usize, usize)>(CAPACITY);
        let ready = &Barrier::new(PRODUCERS + 1);
        let go = &Barrier::new(PRODUCERS + 1);
        let elapsed = thread::scope(|scope| {
            for id in 0..PRODUCERS {
                let tx = tx.clone();
                scope.spawn(move || {
                    let driver = LocalExecutor::new();
                    ready.wait();
                    go.wait();
                    driver.run_until(async {
                        for index in 0..COUNT {
                            tx.send((id, index)).await.unwrap();
                        }
                    });
                });
            }
            drop(tx);
            let driver = LocalExecutor::new();
            let mut next = [0; PRODUCERS];
            ready.wait();
            let start = Instant::now();
            go.wait();
            driver.run_until(async {
                for _ in 0..COUNT * PRODUCERS {
                    let (id, index) = rx.recv().await.unwrap();
                    assert_eq!(next[id], index);
                    next[id] += 1;
                }
            });
            let ns = start.elapsed().as_nanos();
            assert_eq!(next, [COUNT; PRODUCERS]);
            ns
        });
        println!(
            "{},{},{},{},{},{}",
            stringify!($channel),
            $round,
            PRODUCERS,
            COUNT,
            CAPACITY,
            elapsed
        );
    }};
}
fn main() {
    println!("engine,round,producers,per_producer,capacity,elapsed_ns");
    for round in 0..8 {
        if round % 2 == 0 {
            sample!(channel, round);
            sample!(async_channel, round);
        } else {
            sample!(async_channel, round);
            sample!(channel, round);
        }
    }
}
