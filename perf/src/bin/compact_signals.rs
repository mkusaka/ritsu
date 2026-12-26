//! Separate pinned bodies from overlapping wake signal lifetimes.
#![forbid(unsafe_code)]
use ritsu::compact::Executor;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, future::poll_fn, task::Poll};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn main() {
    println!("tasks,spawn_allocations,first_pending_allocations,repeated_poll_allocations");
    for n in [1, 8, 128] {
        let ex = Executor::with_capacity(n);
        let mut tasks = Vec::with_capacity(n);
        let mut region = Region::new(GLOBAL);
        for _ in 0..n {
            tasks.push(ex.spawn_local(poll_fn(|cx| {
                cx.waker().wake_by_ref();
                Poll::<()>::Pending
            })));
        }
        let spawn = region.change_and_reset();
        for _ in 0..n {
            assert!(ex.tick());
        }
        let first = region.change_and_reset();
        for _ in 0..n * 10 {
            assert!(ex.tick());
        }
        let repeat = region.change();
        assert_eq!(spawn.allocations, n);
        assert_eq!(first.allocations, n - 1);
        assert_eq!(repeat.allocations, 0);
        assert_eq!(
            spawn.reallocations + first.reallocations + repeat.reallocations,
            0
        );
        drop(tasks);
        for _ in 0..n {
            assert!(ex.tick());
        }
        assert!(!ex.tick());
        println!(
            "{n},{},{},{}",
            spawn.allocations, first.allocations, repeat.allocations
        );
    }
}
