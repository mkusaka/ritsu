//! Repeated spurious polls of a set with no completed children. The
//! scan comparator performs the former Arena key walk without the
//! cooperative checkpoint, favoring the comparator.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use std::{
    future::{pending, Future},
    pin::Pin,
    task::{Context, Waker},
    time::Instant,
};
use verus_memory::Arena;

const POLLS: usize = 512;
fn main() {
    println!("tasks,round,polls,scan_ns,fifo_ns");
    for count in [32, 256, 1024] {
        let rt = backends::inline(1, count * 2 + 1).unwrap();
        let mut set = rt.join_set();
        let mut arena = Arena::new();
        let mut keys = Vec::new();
        for _ in 0..count {
            keys.push(arena.insert(rt.spawn(pending::<()>()).unwrap()));
            set.spawn(pending::<()>()).unwrap();
        }
        let mut next = std::pin::pin!(set.join_next());
        let cx = &mut Context::from_waker(Waker::noop());
        assert!(next.as_mut().poll(cx).is_pending());
        for round in 0..=8 {
            let start = Instant::now();
            for _ in 0..POLLS {
                for key in &keys {
                    assert!(Pin::new(arena.get_mut(*key).unwrap()).poll(cx).is_pending());
                }
            }
            let scan = start.elapsed().as_nanos();
            let start = Instant::now();
            for _ in 0..POLLS {
                assert!(next.as_mut().poll(cx).is_pending());
            }
            println!(
                "{count},{round},{POLLS},{scan},{}",
                start.elapsed().as_nanos()
            );
        }
        rt.shutdown();
    }
}
