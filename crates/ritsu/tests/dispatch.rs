use ritsu::LocalExecutor;
use std::{
    future::poll_fn,
    panic::{catch_unwind, AssertUnwindSafe},
    task::Poll,
};

#[test]
fn early_root_exit_keeps_queued_work() {
    let ex = LocalExecutor::new();
    let task = ex.spawn_local(async { 42 });
    ex.run_until(async {});
    assert!(catch_unwind(AssertUnwindSafe(|| ex.run_until(async { panic!("root") }))).is_err());
    assert!(ex.tick());
    assert_eq!(ex.run_until(task), Ok(42));
}

#[test]
fn self_waking_root_and_nested_tick_do_not_starve_peers() {
    let ex = LocalExecutor::new();
    let a = ex.spawn_local(async { 1 });
    let b = ex.spawn_local(async { 2 });
    let mut first = true;
    ex.run_until(poll_fn(|cx| {
        if std::mem::take(&mut first) {
            assert!(ex.tick());
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            assert!(!ex.tick());
            Poll::Ready(())
        }
    }));
    assert_eq!(ex.run_until(a), Ok(1));
    assert_eq!(ex.run_until(b), Ok(2));
}
