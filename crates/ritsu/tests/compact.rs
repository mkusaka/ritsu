#![cfg(feature = "compact")]
use ritsu::{compact::Executor, oneshot, Cancelled};
use std::{
    cell::Cell,
    future::{pending, poll_fn},
    rc::Rc,
    task::Poll,
};

#[test]
fn non_send_can_resume_from_remote_thread() {
    let ex = Executor::with_capacity(1);
    let marker = Rc::new(Cell::new(0));
    let local = marker.clone();
    let (tx, rx) = oneshot::channel();
    let parent = ex.spawn_local(async move {
        local.set(rx.await.unwrap());
        local
    });
    assert!(ex.tick());
    std::thread::spawn(move || tx.send(42).unwrap())
        .join()
        .unwrap();
    assert!(Rc::ptr_eq(&ex.run_until(parent).unwrap(), &marker));
    assert_eq!(marker.get(), 42);
}

#[test]
fn completed_handle_cannot_cancel_reused_slot() {
    let ex = Executor::with_capacity(1);
    let old = ex.spawn_local(async { 1 });
    assert!(ex.tick());
    let current = ex.spawn_local(async { 2 });
    old.abort();
    assert_eq!(ex.run_until(current), Ok(2));
    assert_eq!(ex.run_until(old), Ok(1));
}

#[test]
fn stale_remote_wake_does_not_revive_a_cancelled_generation() {
    let ex = Executor::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let task = ex.spawn_local(poll_fn(move |cx| {
        tx.send(cx.waker().clone()).unwrap();
        Poll::<()>::Pending
    }));
    assert!(ex.tick());
    let stale = rx.recv().unwrap();
    task.abort();
    assert_eq!(ex.run_until(task), Err(Cancelled));
    let second = ex.spawn_local(pending::<()>());
    assert!(ex.tick());
    std::thread::spawn(move || stale.wake()).join().unwrap();
    assert!(!ex.tick());
    drop(second);
    assert!(ex.tick());
}

#[test]
fn shutdown_cleans_pending_detached_and_never_started() {
    let ex = Executor::default();
    let marker = Rc::new(());
    let held = marker.clone();
    ex.spawn_local(async move {
        pending::<()>().await;
        drop(held);
    })
    .detach();
    ex.tick();
    let task = ex.spawn_local(pending::<()>());
    drop(ex);
    assert_eq!(Rc::strong_count(&marker), 1);
    assert_eq!(Executor::default().run_until(task), Err(Cancelled));
}

#[test]
fn remote_wake_racing_shutdown_preserves_owner_drop() {
    struct Check(std::thread::ThreadId);
    impl Drop for Check {
        fn drop(&mut self) {
            assert_eq!(self.0, std::thread::current().id());
        }
    }
    for _ in 0..64 {
        let ex = Executor::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let guard = Check(std::thread::current().id());
        ex.spawn_local(async move {
            let _guard = guard;
            poll_fn(move |cx| {
                tx.send(cx.waker().clone()).unwrap();
                Poll::<()>::Pending
            })
            .await;
        })
        .detach();
        ex.tick();
        let waker = rx.recv().unwrap();
        let join = std::thread::spawn(move || waker.wake());
        drop(ex);
        join.join().unwrap();
    }
}

#[test]
fn pinned_local_future_survives_registry_growth_and_remote_last_waker() {
    use std::{marker::PhantomPinned, pin::Pin, task::Context};
    struct Local {
        first: Cell<Option<*const Local>>,
        saved: Rc<Cell<Option<std::task::Waker>>>,
        _pinned: PhantomPinned,
    }
    impl std::future::Future for Local {
        type Output = [u8; 8192];
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let here = std::ptr::from_ref(self.as_ref().get_ref());
            if let Some(old) = self.first.replace(Some(here)) {
                assert_eq!(old, here);
                Poll::Ready([17; 8192])
            } else {
                self.saved.set(Some(cx.waker().clone()));
                Poll::Pending
            }
        }
    }
    let saved = Rc::new(Cell::new(None));
    let ex = Executor::with_capacity(1);
    let task = ex.spawn_local(Local {
        first: Cell::new(None),
        saved: saved.clone(),
        _pinned: PhantomPinned,
    });
    assert!(ex.tick());
    for _ in 0..128 {
        ex.spawn_local(async {}).detach();
    }
    let last = saved.take().unwrap();
    last.wake_by_ref();
    assert_eq!(ex.run_until(task).unwrap(), [17; 8192]);
    drop(ex);
    std::thread::spawn(move || last.wake()).join().unwrap();
}

#[test]
fn abort_before_first_tick_skips_poll_and_reclaims_every_slot() {
    let ex = Executor::with_capacity(4);
    for round in 0..64 {
        let jobs: Vec<_> = (0..4)
            .map(|_| ex.spawn_local(async { panic!("cancelled task was polled") }))
            .collect();
        for job in &jobs {
            job.abort();
            job.abort();
        }
        for job in jobs {
            assert_eq!(ex.run_until(job), Err(Cancelled));
        }
        let result = ex.spawn_local(async move { round });
        assert_eq!(ex.run_until(result), Ok(round));
        assert!(!ex.tick());
    }
}

#[test]
fn abort_during_first_pending_poll_requeues_cleanup() {
    use ritsu::compact::Task;
    use std::cell::RefCell;
    let ex = Executor::with_capacity(1);
    let handle = Rc::new(RefCell::new(None::<Task<()>>));
    let captured = Rc::clone(&handle);
    let task = ex.spawn_local(poll_fn(move |_| {
        captured.borrow().as_ref().unwrap().abort();
        Poll::Pending
    }));
    handle.replace(Some(task));
    assert!(ex.tick());
    let job = handle.take().unwrap();
    assert_eq!(ex.run_until(job), Err(Cancelled));
    assert!(!ex.tick());
}

#[test]
fn root_first_poll_can_wake_itself_without_an_enqueued_task() {
    let ex = Executor::default();
    let mut first = true;
    ex.run_until(poll_fn(|cx| {
        if std::mem::take(&mut first) {
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }));
}

#[test]
fn ready_non_copy_result_outlives_owner_and_drops_once() {
    let marker = Rc::new(());
    let result = {
        let ex = Executor::with_capacity(1);
        let value = marker.clone();
        let task = ex.spawn_local(async move { value });
        ex.tick();
        task
    };
    assert_eq!(Rc::strong_count(&marker), 2);
    let value = Executor::default().run_until(result).unwrap();
    assert!(Rc::ptr_eq(&value, &marker));
    drop(value);
    assert_eq!(Rc::strong_count(&marker), 1);
}

#[test]
fn panic_after_wake_retires_signal_and_allows_new_work() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let ex = Executor::with_capacity(1);
    let (tx, rx) = std::sync::mpsc::channel();
    let task = ex.spawn_local(poll_fn::<(), _>(move |cx| {
        cx.waker().wake_by_ref();
        tx.send(cx.waker().clone()).unwrap();
        panic!("poll");
    }));
    assert!(catch_unwind(AssertUnwindSafe(|| ex.tick())).is_err());
    let stale = rx.recv().unwrap();
    let next = ex.spawn_local(pending::<()>());
    assert!(ex.tick());
    stale.wake();
    assert!(!ex.tick());
    assert_eq!(ex.run_until(task), Err(Cancelled));
    next.abort();
    assert_eq!(ex.run_until(next), Err(Cancelled));
}

#[test]
fn mixed_outputs_can_reenter_the_owner_on_drop() {
    struct Reenter(Rc<Executor>, Rc<Cell<bool>>);
    impl Drop for Reenter {
        fn drop(&mut self) {
            let flag = self.1.clone();
            self.0.spawn_local(async move { flag.set(true) }).detach();
            assert!(self.0.tick());
        }
    }
    let ex = Rc::new(Executor::default());
    let flag = Rc::new(Cell::new(false));
    let value = Reenter(ex.clone(), flag.clone());
    let task = ex.spawn_local(async move { value });
    assert!(ex.tick());
    drop(task);
    assert!(flag.get());
}
