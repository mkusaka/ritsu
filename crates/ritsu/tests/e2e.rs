use ritsu::{channel::oneshot, Cancelled, LocalExecutor};
use std::{
    future::{poll_fn, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{Arc, Weak},
    task::Poll,
};

#[test]
fn one_shot_resolves_before_registration_or_after_parking() {
    for early in [true, false] {
        for abandon in [true, false] {
            let ex = LocalExecutor::new();
            let (sender, receiver) = oneshot::channel();
            let child = ex.spawn_local(receiver);
            let payload = Arc::new(42);
            let weak = Arc::downgrade(&payload);
            if !early {
                assert!(ex.tick());
                assert!(!ex.tick());
            }
            std::thread::spawn(move || {
                if !abandon {
                    sender.send(payload).unwrap();
                }
            })
            .join()
            .unwrap();
            assert!(ex.tick());
            let result = ex.run_until(child).unwrap();
            if abandon {
                assert_eq!(result, Err(oneshot::Closed));
            } else {
                assert!(Weak::ptr_eq(&weak, &Arc::downgrade(&result.unwrap())));
            }
            assert_eq!(weak.strong_count(), 0);
            assert!(!ex.tick());
        }
    }
}

#[test]
fn notification_before_pending_survives_and_coalesces() {
    let ex = LocalExecutor::new();
    let (tx, mut rx) = oneshot::channel();
    let mut sender = Some(tx);
    let child = ex.spawn_local(poll_fn(move |cx| {
        let outcome = Pin::new(&mut rx).poll(cx);
        if let Some(tx) = sender.take() {
            assert!(outcome.is_pending());
            std::thread::spawn(move || tx.send(73).unwrap())
                .join()
                .unwrap();
            cx.waker().wake_by_ref();
        }
        outcome
    }));
    assert!(ex.tick());
    assert!(ex.tick());
    assert!(!ex.tick());
    assert_eq!(ex.run_until(child), Ok(Ok(73)));
}

#[test]
fn withdrawal_after_remote_publication_releases_unconsumed_payload() {
    for shutdown in [false, true] {
        let ex = LocalExecutor::new();
        let (tx, rx) = oneshot::channel();
        let task = ex.spawn_local(rx);
        assert!(ex.tick());
        let marker = Arc::new(());
        let payload = marker.clone();
        std::thread::spawn(move || tx.send(payload).unwrap())
            .join()
            .unwrap();
        if shutdown {
            drop(ex);
        } else {
            task.abort();
            assert!(ex.tick());
            assert!(!ex.tick());
        }
        assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled));
        assert_eq!(Arc::strong_count(&marker), 1);
    }
}

#[test]
fn panic_after_take_retires_stale_signal_and_discards_payload() {
    let ex = LocalExecutor::new();
    let (tx, mut rx) = oneshot::channel();
    let (w, stale) = std::sync::mpsc::channel();
    let task = ex.spawn_local(poll_fn(move |cx| {
        w.send(cx.waker().clone()).unwrap();
        match Pin::new(&mut rx).poll(cx) {
            Poll::Ready(_) => panic!("panic after take"),
            Poll::Pending => Poll::<()>::Pending,
        }
    }));
    assert!(ex.tick());
    let marker = Arc::new(());
    tx.send(marker.clone()).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| ex.tick())).is_err());
    let old = stale.recv().unwrap();
    old.wake();
    assert!(!ex.tick());
    assert_eq!(ex.run_until(task), Err(Cancelled));
    assert_eq!(Arc::strong_count(&marker), 1);
}

#[cfg(target_has_atomic = "64")]
#[test]
fn selected_permit_withdrawal_then_mailbox_to_parent() {
    use ritsu::{internal::mailbox, primitives::Semaphore};
    use std::task::{Context, Waker};
    for cancel_first in [false, true] {
        let ex = LocalExecutor::new();
        let pool = Semaphore::new(1);
        let owned = pool.try_acquire().unwrap();
        let mut first = Box::pin(pool.acquire());
        if cancel_first {
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        let (tx, mut rx) = mailbox::channel();
        let (reply, response) = oneshot::channel();
        let parent = ex.spawn_local(response);
        let remote_pool = pool.clone();
        let worker = ex.spawn_local(async move {
            let value = rx.recv().await.unwrap();
            assert!(rx.recv().await.is_err());
            let permit = remote_pool.acquire().await;
            drop(permit);
            reply.send(value).unwrap();
        });
        assert!(ex.tick());
        assert!(ex.tick());
        std::thread::spawn(move || tx.try_send(253u8).unwrap())
            .join()
            .unwrap();
        assert!(ex.tick());
        assert!(!ex.tick());
        drop(owned);
        drop(first);
        assert_eq!(ex.run_until(parent), Ok(Ok(253)));
        assert_eq!(ex.run_until(worker), Ok(()));
        assert_eq!(pool.available_permits(), 1);
        assert!(!ex.tick());
    }
}

#[test]
fn pending_job_keeps_its_slot_across_reentrant_dispatch_and_growth() {
    use std::rc::Rc;
    let ex = Rc::new(LocalExecutor::new());
    let owner = ex.clone();
    let mut first = true;
    let child = ex.spawn_local(poll_fn(move |cx| {
        if std::mem::take(&mut first) {
            for _ in 0..128 {
                owner.spawn_local(async {}).detach();
            }
            cx.waker().wake_by_ref();
            // The woken job cannot enter the queue until this poll returns.
            for _ in 0..128 {
                assert!(owner.tick());
            }
            assert!(!owner.tick());
            Poll::Pending
        } else {
            Poll::Ready(72)
        }
    }));
    assert!(ex.tick());
    assert!(ex.tick());
    assert_eq!(ex.run_until(child), Ok(72));
    assert!(!ex.tick());
}

#[test]
fn cancelled_pending_destructor_can_dispatch_another_task() {
    use std::{cell::RefCell, rc::Rc};
    struct Reenter(Rc<LocalExecutor>);
    impl Drop for Reenter {
        fn drop(&mut self) {
            self.0.spawn_local(async {}).detach();
            assert!(self.0.tick());
        }
    }
    let ex = Rc::new(LocalExecutor::new());
    let handle = Rc::new(RefCell::new(None::<ritsu::Task<()>>));
    let active = handle.clone();
    let guard = Reenter(ex.clone());
    let child = ex.spawn_local(poll_fn(move |cx| {
        let _keep = &guard;
        cx.waker().wake_by_ref();
        active.borrow().as_ref().unwrap().abort();
        Poll::<()>::Pending
    }));
    *handle.borrow_mut() = Some(child);
    assert!(ex.tick());
    let task = handle.borrow_mut().take().unwrap();
    assert_eq!(ex.run_until(task), Err(Cancelled));
    assert!(!ex.tick());
}
