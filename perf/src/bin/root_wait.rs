//! Measure short remote handoffs and sparse waits through LocalExecutor.
use ritsu::{internal::AtomicWaker, LocalExecutor};
use std::{
    future::poll_fn,
    sync::atomic::{AtomicUsize, Ordering},
    task::Poll,
    thread,
    time::{Duration, Instant},
};

fn main() {
    println!("case,round,iterations,elapsed_ns");
    let budget = std::env::args()
        .nth(2)
        .map(|n| n.parse::<u16>().unwrap())
        .unwrap_or(0);
    let filter = std::env::args().nth(1);
    for round in 0..=4 {
        for (name, count, delay) in [("handoff", 8192, 0), ("sparse", 128, 1000)] {
            if filter.as_deref().is_some_and(|f| f != name) {
                continue;
            }
            let waiter = AtomicWaker::new();
            let requested = AtomicUsize::new(0);
            let completed = AtomicUsize::new(0);
            let elapsed = thread::scope(|scope| {
                let responder = scope.spawn(|| {
                    for item in 1..=count {
                        while requested.load(Ordering::Acquire) < item {
                            thread::park();
                        }
                        if delay > 0 {
                            thread::sleep(Duration::from_micros(delay));
                        }
                        completed.store(item, Ordering::Release);
                        waiter.wake();
                    }
                });
                let owner = LocalExecutor::new();
                let start = Instant::now();
                owner.run_until_with_spin_budget(
                    async {
                        for item in 1..=count {
                            requested.store(item, Ordering::Release);
                            responder.thread().unpark();
                            poll_fn(|cx| {
                                waiter.register(cx.waker());
                                if completed.load(Ordering::Acquire) >= item {
                                    Poll::Ready(())
                                } else {
                                    Poll::Pending
                                }
                            })
                            .await;
                        }
                    },
                    budget,
                );
                let elapsed = start.elapsed().as_nanos();
                responder.join().unwrap();
                elapsed
            });
            println!("{name},{round},{count},{elapsed}");
        }
    }
}
