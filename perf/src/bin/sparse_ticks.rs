//! Self-wake throughput for one active task at different reserved capacities.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{ticket_executor::TicketExecutor, LocalExecutor};
use std::{future::poll_fn, task::Poll, time::Instant};
const TURNS: usize = 16384;
async fn hot() -> usize {
    let mut ticks = 0;
    poll_fn(|cx| {
        ticks += 1;
        if ticks == TURNS {
            Poll::Ready(ticks)
        } else {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await
}

fn main() {
    println!("engine,capacity,round,ticks,ns");
    for capacity in [7, 64, 1024, 4096] {
        let mut local = TicketExecutor::with_capacity(capacity);
        let remote = backends::slots(1, capacity).unwrap();
        let join = LocalExecutor::new();
        for round in 0..=8 {
            let start = Instant::now();
            let (handle, result) = local.try_spawn_result(hot()).ok().unwrap();
            drop(handle);
            local.run();
            assert_eq!(join.run_until(result), Ok(TURNS));
            println!(
                "local,{capacity},{round},{TURNS},{}",
                start.elapsed().as_nanos()
            );
            let start = Instant::now();
            let task = remote.spawn(hot()).unwrap();
            assert_eq!(join.run_until(task), Ok(TURNS));
            println!(
                "worker,{capacity},{round},{TURNS},{}",
                start.elapsed().as_nanos()
            );
        }
    }
}
