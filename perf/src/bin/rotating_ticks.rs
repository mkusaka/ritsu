//! Fixed self-waking jobs at several widths. A single-entry cache misses
//! on every owner transition with two or more permanently runnable jobs.
use ritsu::ticket_executor::TicketExecutor;
use std::{future::poll_fn, task::Poll, time::Instant};
const TOTAL: usize = 65536;
fn main() {
    println!("engine,capacity,round,ticks,ns");
    for width in [1, 2, 8, 64, 512] {
        let mut jobs = TicketExecutor::with_capacity(width);
        for round in 0..=8 {
            for _ in 0..width {
                let mut left = TOTAL / width;
                assert!(jobs
                    .try_spawn(poll_fn(move |cx| {
                        left -= 1;
                        if left == 0 {
                            Poll::Ready(())
                        } else {
                            cx.waker().wake_by_ref();
                            Poll::Pending
                        }
                    }))
                    .is_ok());
            }
            let start = Instant::now();
            jobs.run();
            let elapsed = start.elapsed().as_nanos();
            assert_eq!(jobs.available(), width);
            println!("local,{width},{round},{TOTAL},{elapsed}");
        }
    }
}
