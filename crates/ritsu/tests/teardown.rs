//! A destructor failure must not abandon other pending jobs.
use ritsu::{Cancelled, LocalExecutor};
use std::{
    cell::Cell,
    future::pending,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
};

struct Fault(Rc<Cell<usize>>, &'static str);
impl Drop for Fault {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
        std::panic::panic_any(self.1);
    }
}

async fn waiting(fault: Fault) {
    pending::<()>().await;
    drop(fault);
}

#[test]
fn local_drains_all_then_resumes_first_failure() {
    let ex = LocalExecutor::new();
    let count = Rc::new(Cell::new(0));
    let first = ex.spawn_local(waiting(Fault(count.clone(), "first")));
    let second = ex.spawn_local(waiting(Fault(count.clone(), "second")));
    assert!(ex.tick());
    let failure = catch_unwind(AssertUnwindSafe(|| drop(ex))).unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"first"));
    assert_eq!(count.get(), 2);
    let other = LocalExecutor::new();
    assert_eq!(other.run_until(first), Err(Cancelled));
    assert_eq!(other.run_until(second), Err(Cancelled));
}

#[test]
fn cleanup_during_unwind_preserves_root_failure() {
    let count = Rc::new(Cell::new(0));
    let failure = catch_unwind(AssertUnwindSafe(|| {
        let ex = LocalExecutor::new();
        ex.spawn_local(waiting(Fault(count.clone(), "first")))
            .detach();
        ex.spawn_local(waiting(Fault(count.clone(), "second")))
            .detach();
        panic!("root");
    }))
    .unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"root"));
    assert_eq!(count.get(), 2);
}

#[cfg(target_has_atomic = "64")]
#[test]
fn tickets_retire_and_drain_before_resuming_failure() {
    let mut ex = ritsu::ticket_executor::TicketExecutor::with_capacity(2);
    let count = Rc::new(Cell::new(0));
    let first = ex
        .try_spawn(waiting(Fault(count.clone(), "first")))
        .ok()
        .unwrap();
    let second = ex
        .try_spawn(waiting(Fault(count.clone(), "second")))
        .ok()
        .unwrap();
    assert!(ex.try_tick());
    let failure = catch_unwind(AssertUnwindSafe(|| drop(ex))).unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"first"));
    assert_eq!(count.get(), 2);
    first.abort();
    second.abort();
}
