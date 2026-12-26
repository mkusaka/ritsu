use ritsu::{
    io::timeout,
    sync::{bounded, CancellationToken, Semaphore, TrySendError},
    LocalExecutor,
};
use std::{sync::Arc, time::Duration};
#[test]
fn cancellation_broadcast_survives_listener_drop() {
    let ex = LocalExecutor::new();
    let token = CancellationToken::new();
    let mut listeners = Vec::new();
    for _ in 0..16 {
        let observer = token.clone();
        listeners.push(ex.spawn_local(async move { observer.cancelled().await }));
        assert!(ex.tick());
    }
    drop(listeners.pop());
    assert!(ex.tick());
    let other = token.clone();
    std::thread::spawn(move || assert!(other.cancel()))
        .join()
        .unwrap();
    assert!(!token.cancel());
    ex.run_until(timeout(Duration::from_secs(3), async {
        for waiter in listeners {
            waiter.await.unwrap();
        }
        token.cancelled().await;
    }))
    .unwrap();
}

#[test]
fn bounded_sender_is_resumed_when_capacity_is_released() {
    let ex = LocalExecutor::new();
    let (tx, rx) = bounded(1);
    tx.try_send(1).unwrap();
    assert_eq!(tx.try_send(2), Err(TrySendError::Full(2)));
    let task = ex.spawn_local(async move { tx.send(2).await.unwrap() });
    assert!(ex.tick());
    assert!(!ex.tick());
    assert_eq!(rx.try_recv(), Ok(1));
    assert!(ex.tick());
    ex.run_until(task).unwrap();
    assert_eq!(rx.try_recv(), Ok(2));
    assert!(rx.is_closed());
}

#[test]
fn aborted_holder_releases_permit() {
    let ex = LocalExecutor::new();
    let sem = Arc::new(Semaphore::new(1));
    let inner = sem.clone();
    let holder = ex.spawn_local(async move {
        let _guard = inner.acquire().await;
        std::future::pending::<()>().await;
    });
    assert!(ex.tick());
    assert!(sem.try_acquire().is_none());
    holder.abort();
    assert!(ex.tick());
    assert!(sem.try_acquire().is_some());
}

mod lock_misuse {
    use ritsu::sync::{Mutex, RwLock};
    use std::{
        future::Future,
        panic::{catch_unwind, AssertUnwindSafe},
        pin::pin,
        task::{Context, Poll, Waker},
    };

    fn message<R>(f: impl FnOnce() -> R) -> String {
        let payload = match catch_unwind(AssertUnwindSafe(f)) {
            Ok(_) => return "no panic".into(),
            Err(payload) => payload,
        };
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap()
    }

    #[test]
    fn a_forgotten_guard_is_reported_by_every_unlocked_accessor() {
        let expected = "a guard of this lock was forgotten";
        let mut lock = Mutex::new(1);
        std::mem::forget(lock.try_lock().unwrap());
        assert_eq!(message(|| *lock.get_mut()), expected);
        assert_eq!(message(|| lock.into_inner()), expected);
        for write in [false, true] {
            let mut lock = RwLock::new(1);
            if write {
                std::mem::forget(lock.try_write().unwrap());
            } else {
                std::mem::forget(lock.try_read().unwrap());
            }
            assert_eq!(message(|| *lock.get_mut()), expected);
            assert_eq!(message(|| lock.into_inner()), expected);
        }
    }

    #[test]
    fn a_finished_lock_future_cannot_lock_again() {
        let mut cx = Context::from_waker(Waker::noop());
        let lock = Mutex::new(1);
        for contended in [false, true] {
            let held = contended.then(|| lock.try_lock().unwrap());
            let mut wait = pin!(lock.lock());
            if contended {
                assert!(wait.as_mut().poll(&mut cx).is_pending());
                drop(held);
            }
            let Poll::Ready(guard) = wait.as_mut().poll(&mut cx) else {
                panic!("the lock was free")
            };
            drop(guard);
            assert_eq!(
                message(|| wait.as_mut().poll(&mut cx).is_ready()),
                "lock future polled after completion"
            );
            assert!(lock.try_lock().is_some());
        }
    }

    #[test]
    fn a_recursive_read_waits_behind_a_queued_writer() {
        let mut cx = Context::from_waker(Waker::noop());
        let lock = RwLock::new(1);
        let first = lock.try_read().unwrap();
        let mut writer = Box::pin(lock.write());
        assert!(writer.as_mut().poll(&mut cx).is_pending());
        assert!(lock.try_read().is_none());
        let mut second = pin!(lock.read());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        // Only cancelling the writer lets the second read proceed.
        drop(writer);
        assert!(second.as_mut().poll(&mut cx).is_ready());
        drop(first);
    }
}
