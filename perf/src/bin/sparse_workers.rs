//! Keep multiple original tasks alive after a full queue of peers completes.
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
    println!("survivors,capacity,round,ticks,ns");
    for capacity in [64, 1024, 4096] {
        for survivors in [2, 4, 16, 64] {
            for round in 0..=8 {
                let mut jobs = TicketExecutor::with_capacity(capacity);
                let remaining: Vec<_> = (0..survivors)
                    .map(|_| Rc::new(Cell::new(TURNS / survivors)))
                    .collect();
                for id in 0..capacity {
                    if id % (capacity / survivors) == 0 {
                        let left = remaining[id / (capacity / survivors)].clone();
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
                while jobs.available() != capacity - survivors {
                    assert!(jobs.try_tick());
                }
                let ticks: usize = remaining.iter().map(|left| left.get() + 1).sum();
                let start = Instant::now();
                jobs.run();
                let elapsed = start.elapsed().as_nanos();
                assert!(remaining.iter().all(|left| left.get() == 0));
                assert_eq!(jobs.available(), capacity);
                println!("{survivors},{capacity},{round},{ticks},{elapsed}");
            }
        }
    }
}
