use ritsu::{Cancelled, LocalExecutor};
use std::{
    cell::Cell,
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    rc::Rc,
    task::{Context, Poll},
};

struct Bomb(Rc<Cell<u8>>, bool);
struct Answer(Rc<Cell<u8>>);
impl Drop for Answer {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
        panic!("answer drop");
    }
}
impl Future for Bomb {
    type Output = Answer;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Answer> {
        if self.1 {
            panic!("poll");
        }
        Poll::Ready(Answer(self.0.clone()))
    }
}
impl Drop for Bomb {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
        panic!("child drop");
    }
}

fn check(run: impl FnOnce(), poll: bool, count: &Cell<u8>) {
    let failure = catch_unwind(AssertUnwindSafe(run)).unwrap_err();
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&if poll { "poll" } else { "child drop" })
    );
    assert_eq!(count.get(), if poll { 1 } else { 2 });
}

#[test]
fn failed_local_job_returns_no_value_and_preserves_first_panic() {
    for poll in [false, true] {
        let ex = LocalExecutor::new();
        let count = Rc::new(Cell::new(0));
        let join = ex.spawn_local(Bomb(count.clone(), poll));
        check(
            || {
                ex.tick();
            },
            poll,
            &count,
        );
        assert!(matches!(ex.run_until(join), Err(Cancelled)));
        assert_eq!(ex.run_until(ex.spawn_local(async { 42 })), Ok(42));
    }
}
