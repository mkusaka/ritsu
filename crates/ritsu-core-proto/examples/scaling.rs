//! What one operation costs in locks, wakes and moves with this many workers.
//!
//!     cargo run --release -p ritsu-core-proto --features counters --example scaling -- 8 spawn 10000
//!
//! Prints one line for each count, for all operations together. A second run with twice as
//! many operations removes the cost of the start, also from the system calls of `strace`.
use ritsu_core_proto::runtime::{block_on, counts, Builder, Runtime, Spawner};
use std::{
    future::poll_fn,
    sync::{Arc, Mutex},
    task::{Poll, Waker},
    thread,
    time::Duration,
};

/// A place for one value, for one receiver.
#[derive(Default)]
struct Slot(Mutex<(bool, Option<Waker>)>);
impl Slot {
    fn put(&self) {
        let waker = {
            let mut state = self.0.lock().unwrap();
            state.0 = true;
            state.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
    async fn take(&self) {
        poll_fn(|context| {
            let mut state = self.0.lock().unwrap();
            if std::mem::take(&mut state.0) {
                return Poll::Ready(());
            }
            state.1 = Some(context.waker().clone());
            Poll::Pending
        })
        .await
    }
    fn is_waiting(&self) -> bool {
        self.0.lock().unwrap().1.is_some()
    }
}

async fn spawn_and_join(times: usize) {
    let spawner = Spawner::current().unwrap();
    for _ in 0..times {
        spawner.spawn(async {}).await.unwrap();
    }
}

fn run(runtime: &Runtime, work: &str, workers: usize, times: usize) {
    match work {
        // The other workers have nothing to do.
        "spawn" => block_on(runtime.spawn(spawn_and_join(times))).unwrap(),
        "spawn-everywhere" => {
            let tasks: Vec<_> = (0..workers)
                .map(|_| runtime.spawn(spawn_and_join(times / workers)))
                .collect();
            for task in tasks {
                block_on(task).unwrap();
            }
        }
        // Two tasks send one value back and forth.
        "message" => {
            let slots = Arc::new([Slot::default(), Slot::default()]);
            let other = slots.clone();
            let echo = runtime.spawn(async move {
                for _ in 0..times {
                    other[0].take().await;
                    other[1].put();
                }
            });
            block_on(runtime.spawn(async move {
                for _ in 0..times {
                    slots[0].put();
                    slots[1].take().await;
                }
            }))
            .unwrap();
            block_on(echo).unwrap();
        }
        // This thread wakes a task while all workers sleep.
        "wake" => {
            let slot = Arc::new(Slot::default());
            let other = slot.clone();
            let task = runtime.spawn(async move {
                for _ in 0..times {
                    other.take().await;
                }
            });
            for _ in 0..times {
                while !slot.is_waiting() {
                    thread::yield_now();
                }
                // Time to fall asleep.
                thread::sleep(Duration::from_millis(1));
                slot.put();
            }
            block_on(task).unwrap();
        }
        _ => panic!("spawn, spawn-everywhere, message or wake"),
    }
}

fn main() {
    let mut words = std::env::args().skip(1);
    let mut next = || {
        words
            .next()
            .expect("workers, work and number of operations")
    };
    let workers = next().parse().unwrap();
    let work = next();
    let times = next().parse().unwrap();
    let runtime = Builder::new(workers).build().unwrap();
    let before = counts();
    run(&runtime, &work, workers, times);
    for ((name, now), (_, before)) in counts().iter().zip(before) {
        println!("{name},{}", now - before);
    }
}
