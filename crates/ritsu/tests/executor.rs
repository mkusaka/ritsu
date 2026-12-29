use ritsu::{Cancelled, LocalExecutor};
use std::cell::Cell;
use std::future::{pending, poll_fn};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::mpsc;
use std::task::Poll;
use std::thread;

#[test]
fn local_future_and_borrowing_root() {
    let ex = LocalExecutor::new();
    let state = Rc::new(Cell::new(0));
    let shared = state.clone();
    let task = ex.spawn_local(async move {
        shared.set(1);
        shared
    });
    assert_eq!(state.get(), 0);
    ex.run_until(async {
        assert!(Rc::ptr_eq(&task.await.unwrap(), &state));
    });
    assert_eq!(state.get(), 1);
    assert!(!ex.tick());
}

#[test]
fn coalesces_wakes_during_poll_and_requeues_at_tail() {
    let ex = LocalExecutor::new();
    let first = Rc::new(Cell::new(true));
    let seen = first.clone();
    let task = ex.spawn_local(poll_fn(move |cx| {
        if seen.replace(false) {
            cx.waker().wake_by_ref();
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(42)
        }
    }));
    let other = ex.spawn_local(async { 7 });
    assert!(ex.tick());
    assert!(!first.get());
    assert_eq!(ex.run_until(other), Ok(7));
    assert!(ex.tick());
    assert!(!ex.tick());
    assert_eq!(ex.run_until(task), Ok(42));
}

#[test]
fn remote_wake_reaches_owner_and_stale_wake_is_inert() {
    let ex = LocalExecutor::new();
    let (tx, rx) = mpsc::channel();
    let mut first = true;
    let task = ex.spawn_local(poll_fn(move |cx| {
        if std::mem::take(&mut first) {
            tx.send(cx.waker().clone()).unwrap();
            Poll::Pending
        } else {
            Poll::Ready(thread::current().id())
        }
    }));
    assert!(ex.tick());
    let stale = rx.recv().unwrap();
    let remote = stale.clone();
    thread::spawn(move || remote.wake()).join().unwrap();
    assert!(ex.tick());
    assert_eq!(ex.run_until(task), Ok(thread::current().id()));
    stale.wake();
    assert!(!ex.tick());
}

#[test]
fn idle_abort_releases_future_and_reports_cancellation() {
    let ex = LocalExecutor::new();
    let marker = Rc::new(());
    let held = marker.clone();
    let task = ex.spawn_local(async move {
        pending::<()>().await;
        drop(held);
    });
    assert!(ex.tick());
    assert!(!ex.tick());
    task.abort();
    task.abort();
    assert_eq!(ex.run_until(task), Err(Cancelled));
    assert_eq!(Rc::strong_count(&marker), 1);
    assert!(!ex.tick());
}

#[test]
fn drop_cancels_but_detach_runs() {
    let ex = LocalExecutor::new();
    drop(ex.spawn_local(async { panic!("cancelled task ran") }));
    let flag = Rc::new(Cell::new(false));
    let out = flag.clone();
    ex.spawn_local(async move { out.set(true) }).detach();
    assert!(ex.tick());
    assert!(!flag.get());
    assert!(ex.tick());
    assert!(flag.get());
    assert!(!ex.tick());
}

#[test]
fn shutdown_resolves_outstanding_handle() {
    let ex = LocalExecutor::new();
    let task = ex.spawn_local(pending::<()>());
    drop(ex);
    assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled));
}

#[test]
fn a_waker_can_fire_while_and_after_its_executor_is_dropped() {
    for _ in 0..if cfg!(miri) { 4 } else { 200 } {
        let ex = LocalExecutor::new();
        let (tx, rx) = mpsc::channel();
        let shared = std::sync::Arc::new(());
        let kept = shared.clone();
        let task = ex.spawn_local(poll_fn(move |cx| {
            let _ = &kept;
            tx.send(cx.waker().clone()).unwrap();
            Poll::<()>::Pending
        }));
        assert!(ex.tick());
        let waker = rx.recv().unwrap();
        let start = std::sync::Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                waker.wake_by_ref();
            });
            start.wait();
            drop(ex);
        });
        // The waker keeps neither the future nor the task alive.
        assert_eq!(std::sync::Arc::strong_count(&shared), 1);
        waker.wake();
        assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled));
    }
}

#[test]
fn panic_retires_task_and_executor_remains_usable() {
    let ex = LocalExecutor::new();
    let mut task = ex.spawn_local(async { panic!("task failed") });
    let result = catch_unwind(AssertUnwindSafe(|| ex.run_until(&mut task)));
    assert!(result.is_err());
    assert_eq!(ex.run_until(task), Err(Cancelled));
    assert_eq!(ex.run_until(ex.spawn_local(async { 1 })), Ok(1));
}

#[test]
fn abort_during_poll_respects_the_returned_outcome() {
    use std::cell::RefCell;

    let ex = LocalExecutor::new();
    for ready in [false, true] {
        let handle = Rc::new(RefCell::new(None::<ritsu::Task<u32>>));
        let inner = handle.clone();
        let task = ex.spawn_local(poll_fn(move |cx| {
            cx.waker().wake_by_ref();
            inner.borrow().as_ref().unwrap().abort();
            cx.waker().wake_by_ref();
            if ready {
                Poll::Ready(8)
            } else {
                Poll::Pending
            }
        }));
        handle.replace(Some(task));
        assert!(ex.tick());
        assert!(!ex.tick());
        let outcome = ex.run_until(handle.take().unwrap());
        assert_eq!(outcome, if ready { Ok(8) } else { Err(Cancelled) });
    }
}

#[test]
fn a_remote_wake_can_drive_the_root_when_no_tasks_exist() {
    let ex = LocalExecutor::new();
    let (tx, rx) = mpsc::channel::<std::task::Waker>();
    let worker = thread::spawn(move || rx.recv().unwrap().wake());
    let mut first = true;
    ex.run_until(poll_fn(move |cx| {
        if std::mem::take(&mut first) {
            tx.send(cx.waker().clone()).unwrap();
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }));
    worker.join().unwrap();
}

#[test]
fn dropping_pending_future_can_wake_without_deadlock() {
    struct OnDrop(std::task::Waker);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0.wake_by_ref();
        }
    }

    let ex = LocalExecutor::new();
    let task = ex.spawn_local(async {
        let _guard = poll_fn(|cx| Poll::Ready(OnDrop(cx.waker().clone()))).await;
        pending::<()>().await;
    });
    assert!(ex.tick());
    drop(task);
    assert!(ex.tick());
    assert!(!ex.tick());
}

#[test]
fn old_wakers_cannot_schedule_recycled_slots() {
    let ex = ritsu::LocalExecutor::new();
    let old = ex.spawn_local(std::future::poll_fn(|cx| {
        std::task::Poll::Ready(cx.waker().clone())
    }));
    let stale = ex.run_until(old).unwrap();
    let pending = ex.spawn_local(std::future::pending::<()>());
    assert!(ex.tick());
    stale.wake();
    assert!(!ex.tick());
    pending.abort();
    assert!(ex.run_until(pending).is_err());
}

#[test]
fn nested_spawn_reserves_the_current_slot() {
    let ex = std::rc::Rc::new(ritsu::LocalExecutor::new());
    let inner = ex.clone();
    let parent = ex.spawn_local(async move {
        let child = inner.spawn_local(async { 42 });
        child.await.unwrap()
    });
    assert_eq!(ex.run_until(parent), Ok(42));
}

#[test]
fn joined_storage_never_keeps_payloads_or_confuses_output_types() {
    let ex = LocalExecutor::new();
    let marker = Rc::new(());
    for i in 0..512 {
        let value = marker.clone();
        let task = ex.spawn_local(async move { value });
        assert!(Rc::ptr_eq(&marker, &ex.run_until(task).unwrap()));
        assert_eq!(Rc::strong_count(&marker), 1);
        let other = ex.spawn_local(async move { i });
        assert_eq!(ex.run_until(other), Ok(i));
    }
}

#[test]
fn cancelled_join_cannot_poison_a_later_task() {
    let ex = LocalExecutor::new();
    for i in 0..128 {
        let task = ex.spawn_local(pending::<usize>());
        assert!(ex.tick());
        task.abort();
        assert_eq!(ex.run_until(task), Err(Cancelled));
        assert_eq!(ex.run_until(ex.spawn_local(async move { i })), Ok(i));
        assert!(!ex.tick());
    }
}

#[test]
fn abandoning_a_join_releases_the_observer_before_the_next_tick() {
    use std::{
        future::Future,
        pin::Pin,
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct Observer {
        _sender: ritsu::channel::oneshot::Sender<()>,
    }
    impl Wake for Observer {
        fn wake(self: Arc<Self>) {
            panic!("abandoned observer was woken");
        }
    }
    for detach in [true, false] {
        let ex = LocalExecutor::new();
        let (tx, rx) = ritsu::channel::oneshot::channel();
        let observer = Arc::new(Observer { _sender: tx });
        let weak = Arc::downgrade(&observer);
        let waker = Waker::from(observer);
        let completed = Rc::new(Cell::new(false));
        let flag = completed.clone();
        let mut task = ex.spawn_local(async move {
            assert!(rx.await.is_err());
            flag.set(true);
        });
        assert!(ex.tick());
        assert!(Pin::new(&mut task)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(waker);
        if detach {
            task.detach();
        } else {
            drop(task);
        }
        assert!(weak.upgrade().is_none());
        assert!(ex.tick());
        assert_eq!(completed.get(), detach);
        assert!(!ex.tick());
    }
}

#[test]
fn observer_failure_during_unwind_preserves_child_panic() {
    use std::{
        future::Future,
        pin::Pin,
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct Fault;
    impl Wake for Fault {
        fn wake(self: Arc<Self>) {
            panic!("observer");
        }
    }
    let ex = LocalExecutor::new();
    let mut child = ex.spawn_local(async {
        panic!("child");
    });
    let observer = Waker::from(Arc::new(Fault));
    assert!(Pin::new(&mut child)
        .poll(&mut Context::from_waker(&observer))
        .is_pending());
    let payload = catch_unwind(AssertUnwindSafe(|| ex.tick())).unwrap_err();
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"child"));
    assert_eq!(ex.run_until(child), Err(Cancelled));
    assert_eq!(ex.run_until(ex.spawn_local(async { 9 })), Ok(9));
}

#[test]
fn replacement_and_withdrawal_dispose_faulty_observers_after_unlock() {
    use std::{
        future::Future,
        pin::Pin,
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct Fault;
    impl Wake for Fault {
        fn wake(self: Arc<Self>) {
            panic!("obsolete observer");
        }
    }
    impl Drop for Fault {
        fn drop(&mut self) {
            panic!("observer drop");
        }
    }
    let ex = LocalExecutor::new();
    let mut child = ex.spawn_local(async { 3 });
    for _ in 0..2 {
        let observer = Waker::from(Arc::new(Fault));
        assert!(Pin::new(&mut child)
            .poll(&mut Context::from_waker(&observer))
            .is_pending());
    }
    child.detach();
    assert!(ex.tick());
    assert!(!ex.tick());
}

#[test]
fn detached_and_abandoned_local_outputs_are_disposed_once() {
    struct Fault(Rc<Cell<usize>>);
    impl Drop for Fault {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
            panic!("discarded result");
        }
    }
    let ex = LocalExecutor::new();
    let drops = Rc::new(Cell::new(0));
    let first = Fault(drops.clone());
    ex.spawn_local(async move { first }).detach();
    assert!(ex.tick());
    assert_eq!(drops.get(), 1);
    let second = Fault(drops.clone());
    let child = ex.spawn_local(async move { second });
    assert!(ex.tick());
    assert_eq!(drops.get(), 1);
    drop(child);
    assert_eq!(drops.get(), 2);
    assert_eq!(ex.run_until(ex.spawn_local(async { 9 })), Ok(9));
}
