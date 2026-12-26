use ritsu::{
    future::{buffered, join, race, try_join},
    LocalExecutor,
};
use std::{
    cell::Cell,
    future::{pending, poll_fn, ready, Future},
    num::NonZeroUsize,
    task::{Context, Poll, Waker},
};

struct Guard<'a>(&'a Cell<usize>);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}
#[test]
fn borrowed_children_and_left_bias() {
    let ex = LocalExecutor::new();
    let live = Cell::new(1);
    let loser = Guard(&live);
    assert_eq!(
        ex.run_until(race(ready(3), async move {
            drop(loser);
            panic!("polled loser")
        })),
        3
    );
    assert_eq!(live.get(), 0);
    assert_eq!(
        ex.run_until(join(async { &live }, async {
            ritsu::coop::yield_now().await;
            4
        })),
        (&live, 4)
    );
    live.set(1);
    let sibling = Guard(&live);
    let error = ex.run_until(try_join(ready(Err::<(), _>("left")), async move {
        drop(sibling);
        Err::<(), &'static str>("right")
    }));
    assert_eq!(error, Err("left"));
    assert_eq!(live.get(), 0);
}
#[test]
fn ordered_refill_keeps_a_hard_bound() {
    let live = Cell::new(0);
    let peak = Cell::new(0);
    let finished = Cell::new(0);
    let jobs = (0..80).map(|i| {
        live.set(live.get() + 1);
        peak.set(peak.get().max(live.get()));
        let guard = Guard(&live);
        let done = &finished;
        async move {
            if i == 0 {
                poll_fn(|cx| {
                    if done.get() == 79 {
                        Poll::Ready(())
                    } else {
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    }
                })
                .await;
            }
            done.set(done.get() + 1);
            drop(guard);
            i
        }
    });
    let out = LocalExecutor::new().run_until(buffered(jobs, NonZeroUsize::new(3).unwrap()));
    assert_eq!(out, (0..80).collect::<Vec<_>>());
    assert_eq!(peak.get(), 3);
    assert_eq!(live.get(), 0);
}
#[test]
fn abandonment_drops_only_admitted_work() {
    let live = Cell::new(0);
    let jobs = (0..100).map(|_| {
        live.set(live.get() + 1);
        let guard = Guard(&live);
        async move {
            pending::<()>().await;
            drop(guard)
        }
    });
    let mut op = Box::pin(buffered(jobs, NonZeroUsize::new(4).unwrap()));
    assert!(op
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert_eq!(live.get(), 4);
    drop(op);
    assert_eq!(live.get(), 0);
}
