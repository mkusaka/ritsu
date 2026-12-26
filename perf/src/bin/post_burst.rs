//! Keep one original task alive after a full queue of peers completes.
//! Measure only the self-wake phase after all peers have drained.
use ritsu::ticket_executor::TicketExecutor;
use std::{
    cell::Cell,
    future::{poll_fn, ready},
    rc::Rc,
    task::Poll,
    time::Instant,
};

const TURNS: usize = 16384;

fn main() {
    println!("position,capacity,round,ticks,ns");
    for capacity in [7, 64, 1024, 4096] {
        for position in [0, capacity - 1] {
            for round in 0..=8 {
                let mut jobs = TicketExecutor::with_capacity(capacity);
                let remaining = Rc::new(Cell::new(TURNS));
                for id in 0..capacity {
                    if position == id {
                        let left = remaining.clone();
                        assert!(jobs
                            .try_spawn(poll_fn(move |cx| {
                                if left.get() == 0 {
                                    return Poll::Ready(());
                                }
                                left.set(left.get() - 1);
                                cx.waker().wake_by_ref();
                                Poll::Pending
                            }))
                            .is_ok());
                    } else {
                        assert!(jobs.try_spawn(ready(())).is_ok());
                    }
                }
                while jobs.available() != capacity - 1 {
                    assert!(jobs.try_tick());
                }
                let ticks = remaining.get() + 1;
                let start = Instant::now();
                jobs.run();
                let elapsed = start.elapsed().as_nanos();
                assert_eq!(remaining.get(), 0);
                assert_eq!(jobs.available(), capacity);
                println!("{position},{capacity},{round},{ticks},{elapsed}");
            }
        }
    }
}
