use ritsu::{
    sync::{Event, Semaphore},
    LocalExecutor,
};
use scopebudget::{assert_wakes, Level::Deny, Scope};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
};

fn poll<F: Future + Unpin>(future: &mut F, waker: &Waker) -> Poll<F::Output> {
    Pin::new(future).poll(&mut Context::from_waker(waker))
}

#[derive(Default)]
struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn broadcast_snapshots_only_current_listeners() {
    let event = Event::new();
    let mut early = event.listen();
    let mut replaced = event.listen();
    let old = Arc::new(Count::default());
    let latest = Arc::new(Count::default());
    assert!(poll(&mut replaced, &old.clone().into()).is_pending());
    assert!(poll(&mut replaced, &latest.clone().into()).is_pending());
    drop(event.listen());
    let remote = event.clone();
    assert_eq!(
        thread::spawn(move || remote.notify_all()).join().unwrap(),
        2
    );
    assert_eq!(old.0.load(Ordering::Relaxed), 0);
    assert_eq!(latest.0.load(Ordering::Relaxed), 1);
    assert!(poll(&mut replaced, Waker::noop()).is_ready());
    assert!(poll(&mut early, Waker::noop()).is_ready());
    let mut later = event.listen();
    assert!(poll(&mut later, Waker::noop()).is_pending());
    assert_eq!(event.notify_all(), 1);
}

#[test]
fn granted_credit_skips_cancelled_waiters_and_cannot_be_stolen() {
    let sem = Semaphore::new(1);
    let held = sem.try_acquire().unwrap();
    let mut first = sem.acquire();
    let mut second = sem.acquire();
    let mut third = sem.acquire();
    let counter = Arc::new(Count::default());
    let waker = Waker::from(counter.clone());
    assert!(poll(&mut first, &waker).is_pending());
    assert!(poll(&mut second, &waker).is_pending());
    assert!(poll(&mut third, &waker).is_pending());
    drop(second);
    drop(held);
    assert_eq!(counter.0.load(Ordering::Relaxed), 1);
    assert!(sem.try_acquire().is_none());
    assert!(poll(&mut third, &waker).is_pending());
    drop(first);
    assert_eq!(counter.0.load(Ordering::Relaxed), 2);
    assert_eq!(sem.available_permits(), 0);
    let Poll::Ready(permit) = poll(&mut third, &waker) else {
        panic!("missing grant")
    };
    drop(third);
    assert!(sem.try_acquire().is_none());
    drop(permit);
    assert_eq!(sem.available_permits(), 1);
}

#[test]
fn panicking_replacement_leaves_both_grants_cancellable() {
    struct Fail(Semaphore, Arc<Count>);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            self.1.clone().wake();
            assert!(self.0.try_acquire().is_none());
            panic!("selected");
        }
    }
    let sem = Semaphore::new(2);
    let a = sem.try_acquire().unwrap();
    let b = sem.try_acquire().unwrap();
    let mut head = sem.acquire();
    let mut second = sem.acquire();
    let mut tail = sem.acquire();
    let stale = Arc::new(Count::default());
    let current = Arc::new(Count::default());
    let shared = Arc::new(Count::default());
    let wake = Waker::from(shared.clone());
    assert!(poll(&mut head, &stale.clone().into()).is_pending());
    assert!(poll(&mut second, &wake).is_pending());
    assert!(poll(&mut tail, &wake).is_pending());
    let replacement = Waker::from(Arc::new(Fail(sem.clone(), current.clone())));
    assert!(poll(&mut head, &replacement).is_pending());
    let error = std::panic::catch_unwind(|| drop(a)).unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"selected"));
    assert_eq!(stale.0.load(Ordering::Relaxed), 0);
    assert_eq!(current.0.load(Ordering::Relaxed), 1);
    drop(b);
    assert_eq!(shared.0.load(Ordering::Relaxed), 1);
    drop(head);
    assert_eq!(shared.0.load(Ordering::Relaxed), 2);
    assert!(sem.try_acquire().is_none());
    drop(second);
    drop(tail);
    assert_eq!(sem.available_permits(), 2);
}

#[test]
fn abort_holder_transfers_grant_on_owner() {
    let ex = LocalExecutor::new();
    let sem = Semaphore::new(1);
    let acquire = sem.acquire();
    let holder = ex.spawn_local(async move {
        let _permit = acquire.await;
        std::future::pending::<()>().await;
    });
    assert!(ex.tick());
    let next = ex.spawn_local(sem.acquire());
    assert!(ex.tick());
    holder.abort();
    let permit = ex.run_until(next).unwrap();
    assert_eq!(sem.available_permits(), 0);
    thread::spawn(move || drop(permit)).join().unwrap();
    assert_eq!(sem.available_permits(), 1);
}

#[test]
fn concurrent_grant_and_cancellation_conserve_capacity() {
    let sem = Semaphore::new(1);
    for _ in 0..64 {
        let permit = sem.try_acquire().unwrap();
        let mut waiter = sem.acquire();
        assert!(poll(&mut waiter, Waker::noop()).is_pending());
        let release = thread::spawn(move || drop(permit));
        drop(waiter);
        release.join().unwrap();
        assert_eq!(sem.available_permits(), 1);
    }
}

#[test]
fn callbacks_run_outside_queue_lock() {
    struct Inspect(Semaphore);
    impl Wake for Inspect {
        fn wake(self: Arc<Self>) {
            assert_eq!(self.0.available_permits(), 0);
        }
    }
    impl Drop for Inspect {
        fn drop(&mut self) {
            assert_eq!(self.0.available_permits(), 0);
        }
    }
    let sem = Semaphore::new(1);
    let held = sem.try_acquire().unwrap();
    let mut waiter = sem.acquire();
    for _ in 0..2 {
        let waker = Waker::from(Arc::new(Inspect(sem.clone())));
        assert!(poll(&mut waiter, &waker).is_pending());
    }
    drop(held);
    drop(waiter);
    assert_eq!(sem.available_permits(), 1);
}

#[test]
fn capacity_boundaries() {
    let max = Semaphore::new(usize::MAX);
    drop(max.try_acquire().unwrap());
    assert_eq!(max.available_permits(), usize::MAX);
    let zero = Semaphore::new(0);
    assert!(zero.try_acquire().is_none());
    assert!(poll(&mut zero.acquire(), Waker::noop()).is_pending());
    assert_eq!(zero.available_permits(), 0);
}

#[test]
fn notify_coalesces_unused_signals_and_redirects_grants() {
    let signal = ritsu::sync::Notify::new();
    signal.notify_one();
    signal.notify_one();
    let mut selected = signal.notified();
    let mut next = signal.notified();
    assert!(poll(&mut signal.notified(), Waker::noop()).is_ready());
    let counter = Arc::new(Count::default());
    let waker = Waker::from(counter.clone());
    assert!(poll(&mut selected, &waker).is_pending());
    assert!(poll(&mut next, &waker).is_pending());
    assert_wakes!(
        Scope::new("ritsu::sync::Notify::notify_one", Deny),
        &counter.0,
        1,
        {
            signal.notify_one();
        }
    );
    assert_eq!(counter.0.load(Ordering::Relaxed), 1);
    assert!(poll(&mut next, &waker).is_pending());
    assert_wakes!(
        Scope::new("ritsu::sync::Notified::drop::redirect", Deny),
        &counter.0,
        1,
        {
            drop(selected);
        }
    );
    assert_eq!(counter.0.load(Ordering::Relaxed), 2);
    assert!(poll(&mut next, &waker).is_ready());
    assert!(poll(&mut signal.notified(), Waker::noop()).is_pending());
}

#[test]
fn notify_preserves_distinct_waiters_and_merges_unused_redelivery() {
    let signal = ritsu::sync::Notify::new();
    let mut first = signal.notified();
    let mut second = signal.notified();
    assert!(poll(&mut first, Waker::noop()).is_pending());
    assert!(poll(&mut second, Waker::noop()).is_pending());
    signal.notify_one();
    signal.notify_one();
    signal.notify_one();
    drop(first);
    assert!(poll(&mut second, Waker::noop()).is_ready());
    assert!(poll(&mut signal.notified(), Waker::noop()).is_ready());
    assert!(poll(&mut signal.notified(), Waker::noop()).is_pending());
}

#[test]
fn park_consumes_one_buffered_or_remote_wake() {
    use std::time::Duration;
    let mut parker = ritsu::internal::Parker::new();
    let sender = parker.unparker();
    sender.unpark();
    sender.unpark();
    parker.park();
    assert!(!parker.park_timeout(Duration::ZERO));
    let remote = thread::spawn(move || sender.unpark());
    assert!(parker.park_timeout(Duration::from_secs(5)));
    remote.join().unwrap();
    assert!(!parker.park_timeout(Duration::ZERO));
}

#[test]
fn permit_service_cannot_be_overtaken_under_cancellation_and_refill() {
    let sem = Semaphore::new(1);
    let mut held = sem.try_acquire().unwrap();
    let mut queue = std::collections::VecDeque::new();
    let mut expected = std::collections::VecDeque::new();
    for id in 0..257 {
        let mut future = sem.acquire();
        let observer = Arc::new(Count::default());
        assert!(poll(&mut future, Waker::noop()).is_pending());
        assert!(poll(&mut future, &observer.clone().into()).is_pending());
        queue.push_back((id, future, observer));
        expected.push_back(id);
    }
    for id in 257..514 {
        drop(held);
        // A selected waiter owns its reservation even while unpolled.
        assert!(sem.try_acquire().is_none());
        let mut later = sem.acquire();
        let observer = Arc::new(Count::default());
        assert!(poll(&mut later, &observer.clone().into()).is_pending());
        queue.push_back((id, later, observer));
        expected.push_back(id);
        if id % 3 == 0 {
            let (_, cancelled, selected) = queue.pop_front().unwrap();
            assert_eq!(selected.0.load(Ordering::Relaxed), 1);
            drop(cancelled);
            expected.pop_front();
            let (_, cancelled, unselected) = queue.remove(1).unwrap();
            drop(cancelled);
            assert_eq!(unselected.0.load(Ordering::Relaxed), 0);
            expected.remove(1);
        }
        let (served, mut future, observer) = queue.pop_front().unwrap();
        assert_eq!(Some(served), expected.pop_front());
        assert_eq!(observer.0.load(Ordering::Relaxed), 1);
        let Poll::Ready(permit) = poll(&mut future, Waker::noop()) else {
            panic!("lost selected ticket")
        };
        held = permit;
    }
    drop(queue);
    drop(held);
    assert_eq!(sem.available_permits(), 1);
}

#[test]
fn broadcast_completes_other_callbacks_before_propagating_panic() {
    struct Fail;
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            panic!("listener panicked");
        }
    }
    let event = Event::new();
    let mut first = event.listen();
    let mut second = event.listen();
    let observer = Arc::new(Count::default());
    let normal = Waker::from(observer.clone());
    assert!(poll(&mut first, &Waker::from(Arc::new(Fail))).is_pending());
    assert!(poll(&mut second, &normal).is_pending());
    let error = std::panic::catch_unwind(|| event.notify_all()).unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"listener panicked"));
    assert_eq!(observer.0.load(Ordering::SeqCst), 1);
    assert!(poll(&mut first, &normal).is_ready());
    assert!(poll(&mut second, &normal).is_ready());
    let mut later = event.listen();
    drop((first, second));
    assert!(poll(&mut later, &normal).is_pending());
    assert_eq!(event.notify_all(), 1);
    assert!(poll(&mut later, &normal).is_ready());
}

#[test]
fn hostile_secondary_payload_cannot_interrupt_a_detached_batch() {
    struct Bomb;
    impl Drop for Bomb {
        fn drop(&mut self) {
            panic!("secondary destructor");
        }
    }
    struct Fail(bool);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            if self.0 {
                panic!("first callback");
            }
            std::panic::panic_any(Bomb);
        }
    }
    let event = Event::new();
    let mut first = event.listen();
    let mut second = event.listen();
    let mut last = event.listen();
    let count = Arc::new(Count::default());
    assert!(poll(&mut first, &Waker::from(Arc::new(Fail(true)))).is_pending());
    assert!(poll(&mut second, &Waker::from(Arc::new(Fail(false)))).is_pending());
    assert!(poll(&mut last, &Waker::from(count.clone())).is_pending());
    let error = std::panic::catch_unwind(|| event.notify_all()).unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"first callback"));
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert!(poll(&mut last, Waker::noop()).is_ready());
}

#[test]
fn unwinding_guard_and_broadcast_preserve_original_failure() {
    struct Fail;
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            panic!("callback during unwind");
        }
    }
    struct Broadcast(Event);
    impl Drop for Broadcast {
        fn drop(&mut self) {
            self.0.notify_all();
        }
    }
    let semaphore = Semaphore::new(1);
    let held = semaphore.try_acquire().unwrap();
    let mut next = semaphore.acquire();
    let event = Event::new();
    let mut wait = event.listen();
    let bad = Waker::from(Arc::new(Fail));
    assert!(poll(&mut next, &bad).is_pending());
    assert!(poll(&mut wait, &bad).is_pending());
    let error = std::panic::catch_unwind(move || {
        let _broadcast = Broadcast(event);
        let _guard = held;
        panic!("outer");
    })
    .unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"outer"));
    assert!(poll(&mut next, Waker::noop()).is_ready());
    assert!(poll(&mut wait, Waker::noop()).is_ready());
    assert_eq!(semaphore.available_permits(), 1);
}

#[test]
fn inline_cancellation_keeps_older_overflow_subscriptions_first() {
    let queue = ritsu::internal::WaitQueue::new();
    let first = queue.register();
    let mut second = queue.register();
    drop(first);
    let mut third = queue.register();
    assert_eq!(queue.len(), 2);
    assert!(queue.wake_one());
    assert!(poll(&mut second, Waker::noop()).is_ready());
    assert!(poll(&mut third, Waker::noop()).is_pending());
    assert_eq!(queue.wake_all(), 1);
    let mut fourth = queue.register();
    drop(third);
    assert_eq!(queue.len(), 1);
    assert!(poll(&mut fourth, Waker::noop()).is_pending());
    assert!(queue.wake_one());
    assert!(poll(&mut fourth, Waker::noop()).is_ready());
    assert!(queue.is_empty());
}

#[test]
fn redirected_buffer_keeps_the_latest_observer_and_cleared_allocation() {
    let pool = ritsu::io::BufferPool::new(1, 4).unwrap();
    let mut buffer = pool.try_acquire().unwrap();
    buffer.fill(42);
    let address = buffer.as_ptr();
    let mut second = std::pin::pin!(pool.acquire());
    let mut last = std::pin::pin!(pool.acquire());
    let [head, stale, fresh, tail] = std::array::from_fn(|_| Arc::new(Count::default()));
    {
        let mut first = std::pin::pin!(pool.acquire());
        assert!(poll(&mut first, &head.clone().into()).is_pending());
        assert!(poll(&mut second, &stale.clone().into()).is_pending());
        assert!(poll(&mut second, &fresh.clone().into()).is_pending());
        assert!(poll(&mut last, &tail.clone().into()).is_pending());
        drop(buffer);
        assert_eq!(head.0.load(Ordering::Relaxed), 1);
        assert_eq!(fresh.0.load(Ordering::Relaxed), 0);
    }
    assert_eq!(stale.0.load(Ordering::Relaxed), 0);
    assert_eq!(fresh.0.load(Ordering::Relaxed), 1);
    assert_eq!(tail.0.load(Ordering::Relaxed), 0);
    assert!(pool.try_acquire().is_none());
    let Poll::Ready(buffer) = poll(&mut second, Waker::noop()) else {
        panic!("the second waiter lost the forwarded buffer")
    };
    assert_eq!(buffer.as_ptr(), address);
    assert_eq!(&*buffer, &[0; 4]);
    drop(buffer);
    assert_eq!(tail.0.load(Ordering::Relaxed), 1);
    let Poll::Ready(buffer) = poll(&mut last, Waker::noop()) else {
        panic!("the remaining waiter did not receive its buffer")
    };
    drop(buffer);
    assert_eq!(pool.available(), 1);
}

#[test]
fn a_delayed_recipient_keeps_one_grant_without_blocking_the_other() {
    let sem = Semaphore::new(2);
    let one = sem.try_acquire().unwrap();
    let two = sem.try_acquire().unwrap();
    let mut first = sem.acquire();
    let mut later = sem.acquire();
    let head = Arc::new(Count::default());
    let next = Arc::new(Count::default());
    assert!(poll(&mut first, &head.clone().into()).is_pending());
    assert!(poll(&mut later, &next.clone().into()).is_pending());
    drop(one);
    assert_eq!(head.0.load(Ordering::Relaxed), 1);
    assert_eq!(next.0.load(Ordering::Relaxed), 0);
    drop(two);
    assert_eq!(next.0.load(Ordering::Relaxed), 1);
    assert!(sem.try_acquire().is_none());
    let Poll::Ready(permit) = poll(&mut later, Waker::noop()) else {
        panic!("the second grant was blocked by an earlier recipient")
    };
    drop(permit);
    for _ in 0..128 {
        let _turn = sem.try_acquire().unwrap();
        assert!(sem.try_acquire().is_none());
    }
    assert_eq!(sem.available_permits(), 1);
    let Poll::Ready(permit) = poll(&mut first, Waker::noop()) else {
        panic!("the delayed recipient lost its grant")
    };
    drop(permit);
    assert_eq!(sem.available_permits(), 2);
}

#[test]
fn selected_callbacks_during_unwind_preserve_the_outer_failure() {
    use ritsu::{
        internal::{AtomicWaker, WaitQueue},
        sync::{Condvar, Mutex},
    };

    struct Fail;
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            panic!("selected callback");
        }
    }
    struct FailDrop;
    impl Wake for FailDrop {
        fn wake(self: Arc<Self>) {
            drop(self);
        }
    }
    impl Drop for FailDrop {
        fn drop(&mut self) {
            panic!("retiring observer");
        }
    }
    struct Notify<'a>(&'a AtomicWaker, &'a AtomicWaker, &'a WaitQueue, &'a Condvar);
    impl Drop for Notify<'_> {
        fn drop(&mut self) {
            self.0.wake();
            self.1.register(Waker::noop());
            self.2.wake_one();
            self.3.notify_one();
        }
    }

    let bad = Waker::from(Arc::new(Fail));
    let slot = AtomicWaker::new();
    slot.register(&bad);
    let replaced = AtomicWaker::new();
    replaced.register(&Waker::from(Arc::new(FailDrop)));
    let queue = WaitQueue::new();
    let mut listener = queue.register();
    assert!(poll(&mut listener, &bad).is_pending());
    let lock = Mutex::new(3);
    let condition = Condvar::new();
    let mut waiter = std::pin::pin!(condition.wait(lock.try_lock().unwrap()));
    assert!(poll(&mut waiter, &bad).is_pending());

    let error = std::panic::catch_unwind(|| {
        let _notify = Notify(&slot, &replaced, &queue, &condition);
        panic!("outer failure");
    })
    .unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"outer failure"));
    assert!(slot.take().is_none());
    assert!(replaced.take().is_some());
    assert!(poll(&mut listener, Waker::noop()).is_ready());
    let Poll::Ready(guard) = poll(&mut waiter, Waker::noop()) else {
        panic!("the condition lost its selected waiter")
    };
    assert_eq!(*guard, 3);

    slot.register(&bad);
    let ordinary = std::panic::catch_unwind(|| slot.wake()).unwrap_err();
    assert_eq!(ordinary.downcast_ref::<&str>(), Some(&"selected callback"));
}
