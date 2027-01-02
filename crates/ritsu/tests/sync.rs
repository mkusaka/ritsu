use ritsu::{
    channel::{bounded, TrySendError},
    sync::{CancellationToken, Semaphore},
    time::timeout,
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

#[test]
fn premise_a_permit_is_handed_off_during_application_unwind() {
    use std::{
        future::Future,
        panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
        pin::pin,
        task::{Context, Poll, Waker},
    };

    let semaphore = Semaphore::new(1);
    let held = semaphore.try_acquire().unwrap();
    let (mut first, mut second) = (pin!(semaphore.acquire()), pin!(semaphore.acquire()));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    let cause = catch_unwind(AssertUnwindSafe(move || {
        let _held = held;
        resume_unwind(Box::new(7));
    }))
    .unwrap_err();
    assert_eq!(cause.downcast_ref::<i32>(), Some(&7));
    assert!(second.as_mut().poll(&mut cx).is_pending());
    let Poll::Ready(permit) = first.as_mut().poll(&mut cx) else {
        panic!("oldest waiter lost the permit");
    };
    drop(permit);
    let Poll::Ready(permit) = second.as_mut().poll(&mut cx) else {
        panic!("successor lost the permit");
    };
    drop(permit);
    assert_eq!(semaphore.available_permits(), 1);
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

mod mutex_storage {
    use ritsu::sync::{Mutex, MutexGuard, OwnedMutexGuard, RwLock};
    use std::{
        cell::Cell,
        future::Future,
        panic::{catch_unwind, AssertUnwindSafe},
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Waker},
    };

    fn poll<F: Future>(future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn the_value_keeps_its_address_across_owners() {
        let mut lock = Mutex::new([7u8; 1024]);
        let first = lock.try_lock().unwrap();
        let address = first.as_ptr();
        let limit = 2 * size_of::<usize>();
        #[cfg(feature = "runtime-debug")]
        let limit = limit + size_of::<ritsu::runtime_debug::locks::Hold>();
        assert!(size_of_val(&first) <= limit);
        let mut wait = Box::pin(lock.lock());
        assert!(poll(wait.as_mut()).is_pending());
        drop(first);
        let Poll::Ready(mut second) = poll(wait.as_mut()) else {
            panic!("the waiter was not selected")
        };
        drop(wait);
        assert_eq!(second.as_ptr(), address);
        second[1023] = 8;
        drop(second);
        assert_eq!(lock.get_mut().as_ptr(), address);
        assert_eq!(lock.into_inner()[1022..], [7, 8]);
    }

    #[test]
    fn an_owned_guard_outlives_every_other_handle() {
        let marker = Arc::new(());
        let lock = Arc::new(Mutex::new(vec![marker.clone()]));
        let mut guard = lock.clone().try_lock_owned().unwrap();
        assert!(lock.clone().try_lock_owned().is_none());
        drop(lock);
        let added = marker.clone();
        std::thread::spawn(move || guard.push(added))
            .join()
            .unwrap();
        assert_eq!(Arc::strong_count(&marker), 1);
    }

    #[test]
    fn owned_and_borrowing_waiters_share_one_queue() {
        let lock = Arc::new(Mutex::new(1));
        let held = lock.clone().try_lock_owned().unwrap();
        let mut selected = Box::pin(lock.clone().lock_owned());
        let mut borrowing = pin!(lock.lock());
        let mut last = pin!(lock.clone().lock_owned());
        assert!(poll(selected.as_mut()).is_pending());
        assert!(poll(borrowing.as_mut()).is_pending());
        assert!(poll(last.as_mut()).is_pending());
        drop(held);
        // The lock is reserved, so nobody can overtake.
        assert!(lock.try_lock().is_none());
        assert!(lock.clone().try_lock_owned().is_none());
        assert!(poll(last.as_mut()).is_pending());
        // Cancelling the selected call forwards the reservation.
        drop(selected);
        let Poll::Ready(mut guard) = poll(borrowing.as_mut()) else {
            panic!("the reservation was lost")
        };
        *guard += 1;
        assert!(poll(last.as_mut()).is_pending());
        drop(guard);
        let Poll::Ready(guard) = poll(last.as_mut()) else {
            panic!("the last waiter was not selected")
        };
        assert_eq!(*guard, 2);
        drop(guard);
        assert!(lock.try_lock().is_some());
    }

    #[test]
    fn owned_read_and_write_guards_outlive_every_other_handle() {
        let marker = Arc::new(());
        let lock = Arc::new(RwLock::new(vec![marker.clone()]));
        let readers = [
            lock.clone().try_read_owned().unwrap(),
            lock.clone().try_read_owned().unwrap(),
        ];
        assert!(lock.clone().try_write_owned().is_none());
        drop(readers);
        let mut guard = lock.clone().try_write_owned().unwrap();
        assert!(lock.clone().try_read_owned().is_none());
        assert!(lock.clone().try_write_owned().is_none());
        drop(lock);
        let added = marker.clone();
        std::thread::spawn(move || guard.push(added))
            .join()
            .unwrap();
        assert_eq!(Arc::strong_count(&marker), 1);
        let lock = Arc::new(RwLock::new(marker.clone()));
        let guard = lock.try_read_owned().unwrap();
        assert_eq!(Arc::strong_count(&guard), 2);
        drop(guard);
        assert_eq!(Arc::strong_count(&marker), 1);
    }

    #[test]
    fn owned_writers_hold_back_readers_until_they_leave() {
        let lock = Arc::new(RwLock::new(1));
        let held = lock.clone().try_read_owned().unwrap();
        let mut writer = Box::pin(lock.clone().write_owned());
        let mut borrowing = pin!(lock.write());
        let mut reader = pin!(lock.clone().read_owned());
        assert!(poll(writer.as_mut()).is_pending());
        assert!(poll(borrowing.as_mut()).is_pending());
        assert!(poll(reader.as_mut()).is_pending());
        // Queued writers keep their turn against new readers.
        assert!(lock.try_read().is_none());
        assert!(lock.clone().try_read_owned().is_none());
        // The first writer already owns the gate. Cancelling passes it on.
        drop(writer);
        assert!(poll(reader.as_mut()).is_pending());
        assert!(poll(borrowing.as_mut()).is_pending());
        drop(held);
        let Poll::Ready(mut guard) = poll(borrowing.as_mut()) else {
            panic!("the last reader did not admit the writer")
        };
        *guard += 1;
        assert!(poll(reader.as_mut()).is_pending());
        drop(guard);
        let Poll::Ready(guard) = poll(reader.as_mut()) else {
            panic!("the reader was not selected")
        };
        assert_eq!(*guard, 2);
        drop(guard);
        assert!(lock.try_write().is_some());
    }

    #[test]
    fn owned_acquisitions_respect_the_poll_budget() {
        use ritsu::coop;
        let lock = Arc::new(RwLock::new(0));
        let ex = ritsu::LocalExecutor::new();
        ex.run_until(async {
            // Without charges one poll would run this loop to its end.
            let mut other = 0;
            let count = std::cell::Cell::new(0);
            let busy = async {
                for _ in 0..coop::DEFAULT_BUDGET {
                    *lock.clone().write_owned().await += 1;
                    let _ = *lock.clone().read_owned().await;
                    count.set(count.get() + 1);
                }
            };
            let watch = async {
                other = count.get();
            };
            ritsu::future::join(busy, watch).await;
            assert!(other < coop::DEFAULT_BUDGET, "{other}");
        });
        assert_eq!(*lock.try_read().unwrap(), coop::DEFAULT_BUDGET);
    }

    #[test]
    fn a_panicking_value_destructor_releases_the_lock() {
        struct Loud(u8);
        impl Drop for Loud {
            fn drop(&mut self) {
                if self.0 == 1 {
                    panic!("loud");
                }
            }
        }
        let lock = Arc::new(Mutex::new(Loud(1)));
        let mut wait = pin!(lock.lock());
        let failure = catch_unwind(AssertUnwindSafe(|| {
            let mut guard = lock.clone().try_lock_owned().unwrap();
            assert!(poll(wait.as_mut()).is_pending());
            *guard = Loud(2);
        }));
        assert_eq!(failure.unwrap_err().downcast_ref(), Some(&"loud"));
        let Poll::Ready(guard) = poll(wait) else {
            panic!("the unwinding guard kept the lock")
        };
        assert_eq!(guard.0, 2);
    }

    // An inherent constant wins over the trait's if its bound holds.
    trait No {
        const SEND: bool = false;
        const SYNC: bool = false;
    }
    impl<T: ?Sized> No for T {}
    struct Sends<T: ?Sized>(std::marker::PhantomData<T>);
    impl<T: ?Sized + Send> Sends<T> {
        const SEND: bool = true;
    }
    struct Syncs<T: ?Sized>(std::marker::PhantomData<T>);
    impl<T: ?Sized + Sync> Syncs<T> {
        const SYNC: bool = true;
    }

    #[test]
    fn auto_traits_follow_the_value() {
        type Local = std::rc::Rc<()>;
        type Unshared = Cell<u8>;
        assert_eq!(
            [
                Syncs::<Mutex<Unshared>>::SYNC,
                Syncs::<Mutex<Local>>::SYNC,
                Sends::<Mutex<Local>>::SEND,
            ],
            [true, false, false]
        );
        assert_eq!(
            [
                Sends::<MutexGuard<'_, Unshared>>::SEND,
                Syncs::<MutexGuard<'_, Unshared>>::SYNC,
                Syncs::<MutexGuard<'_, u8>>::SYNC,
                Sends::<MutexGuard<'_, Local>>::SEND,
            ],
            [true, false, true, false]
        );
        assert_eq!(
            [
                Sends::<OwnedMutexGuard<Unshared>>::SEND,
                Syncs::<OwnedMutexGuard<Unshared>>::SYNC,
                Syncs::<OwnedMutexGuard<u8>>::SYNC,
                Sends::<OwnedMutexGuard<Local>>::SEND,
            ],
            [true, false, true, false]
        );
    }
}
