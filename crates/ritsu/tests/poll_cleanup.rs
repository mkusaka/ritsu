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

#[cfg(target_has_atomic = "64")]
#[test]
fn failed_ticket_job_releases_slot_and_closes_result() {
    use ritsu::ticket_executor::TicketExecutor;
    for poll in [false, true] {
        let mut ex = TicketExecutor::with_capacity(1);
        let count = Rc::new(Cell::new(0));
        let (_, rx) = ex.try_spawn_result(Bomb(count.clone(), poll)).ok().unwrap();
        check(
            || {
                ex.try_tick();
            },
            poll,
            &count,
        );
        assert!(LocalExecutor::new().run_until(rx).is_err());
        assert_eq!(ex.available(), 1);
    }
}

#[cfg(target_has_atomic = "64")]
#[test]
fn plain_ticket_job_can_unwind_through_a_failing_destructor() {
    use ritsu::ticket_executor::TicketExecutor;
    struct Plain(Bomb);
    impl Future for Plain {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            Pin::new(&mut self.get_mut().0).poll(cx).map(drop)
        }
    }
    let mut ex = TicketExecutor::with_capacity(1);
    let count = Rc::new(Cell::new(0));
    assert!(ex.try_spawn(Plain(Bomb(count.clone(), true))).is_ok());
    check(
        || {
            ex.try_tick();
        },
        true,
        &count,
    );
    assert_eq!(ex.available(), 1);
}
