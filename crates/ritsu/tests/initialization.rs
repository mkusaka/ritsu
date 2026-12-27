use ritsu::{
    sync::{Condvar, Mutex, OnceCell, OnceLock},
    LocalExecutor,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Waker},
};

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn cancelled_initializer_returns_the_turn_and_publication_survives_refill() {
    let mut cell = OnceCell::new();
    {
        let mut observer = std::pin::pin!(cell.wait());
        assert!(poll(observer.as_mut()).is_pending());
        let mut contender = std::pin::pin!(cell.get_or_init(|| async { 42 }));
        {
            let mut first = std::pin::pin!(cell.get_or_init(std::future::pending));
            assert!(poll(first.as_mut()).is_pending());
            assert!(poll(contender.as_mut()).is_pending());
        }
        assert_eq!(poll(contender.as_mut()), Poll::Ready(&42));
        assert_eq!(poll(observer.as_mut()), Poll::Ready(&42));
        assert_eq!(poll(std::pin::pin!(cell.set(10))), Poll::Ready(Err(10)));
    }
    assert_eq!(cell.take(), Some(42));
    assert!(poll(std::pin::pin!(cell.wait())).is_pending());
    assert_eq!(poll(std::pin::pin!(cell.set(8))), Poll::Ready(Ok(())));
    *cell.get_mut().unwrap() += 1;
    assert_eq!(cell.into_inner(), Some(9));
}

#[test]
fn failure_and_panic_do_not_initialize() {
    let cell = OnceLock::<usize>::new();
    let ex = LocalExecutor::new();
    assert_eq!(
        ex.run_until(cell.get_or_try_init(|| async { Err("retry") })),
        Err("retry")
    );
    let result = std::panic::catch_unwind(|| {
        let _ = poll(std::pin::pin!(
            cell.get_or_init(|| async { panic!("test unwind") })
        ));
    });
    assert!(result.is_err());
    assert!(cell.get().is_none());
    assert_eq!(*ex.run_until(cell.get_or_init(|| async { 5 })), 5);
    assert_eq!(
        *ex.run_until(cell.get_or_init(|| async { panic!("duplicate") })),
        5
    );
}

#[test]
fn a_single_initializer_wins_on_independent_drivers() {
    let calls = Arc::new(AtomicUsize::new(0));
    let cell = Arc::new(OnceCell::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let cell = cell.clone();
            let calls = calls.clone();
            scope.spawn(move || {
                let value = LocalExecutor::new().run_until(cell.get_or_init(|| async {
                    calls.fetch_add(1, Ordering::Relaxed);
                    ritsu::coop::yield_now().await;
                    10usize
                }));
                assert_eq!(*value, 10);
            });
        }
    });
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn cancellation_during_reacquire_forwards_a_single_wake() {
    let lock = Mutex::new(1);
    let cv = Condvar::new();
    assert!(!cv.notify_one());
    let mut first = Box::pin(cv.wait(lock.try_lock().unwrap()));
    assert!(poll(first.as_mut()).is_pending());
    let mut second = std::pin::pin!(cv.wait(lock.try_lock().unwrap()));
    assert!(poll(second.as_mut()).is_pending());
    let mut held = lock.try_lock().unwrap();
    *held = 42;
    assert!(cv.notify_one());
    assert!(poll(first.as_mut()).is_pending());
    drop(first);
    assert!(poll(second.as_mut()).is_pending());
    drop(held);
    let Poll::Ready(guard) = poll(second.as_mut()) else {
        panic!()
    };
    assert_eq!(*guard, 42);
    assert!(!cv.notify_one());
}

#[test]
fn cancelling_a_broadcast_recipient_cannot_release_a_future_waiter() {
    let lock = Mutex::new(0);
    let cv = Condvar::new();
    let mut old = Box::pin(cv.wait(lock.try_lock().unwrap()));
    assert!(poll(old.as_mut()).is_pending());
    assert_eq!(cv.notify_all(), 1);
    let mut new = std::pin::pin!(cv.wait(lock.try_lock().unwrap()));
    assert!(poll(new.as_mut()).is_pending());
    drop(old);
    assert!(poll(new.as_mut()).is_pending());
    assert_eq!(cv.notify_all(), 1);
    assert!(poll(new.as_mut()).is_ready());
}

#[test]
fn repeated_notifications_recheck_the_predicate() {
    let lock = Mutex::new(0usize);
    let cv = Condvar::new();
    let mut result = std::pin::pin!(cv.wait_while(lock.try_lock().unwrap(), |value| *value < 2));
    for n in 1..=2 {
        assert!(poll(result.as_mut()).is_pending());
        *lock.try_lock().unwrap() = n;
        assert!(cv.notify_one());
    }
    let Poll::Ready(value) = poll(result.as_mut()) else {
        panic!()
    };
    assert_eq!(*value, 2);
}

#[test]
fn a_single_notification_is_forwarded_after_a_later_broadcast() {
    use ritsu::sync::{Condvar, Mutex};
    let mut cx = Context::from_waker(Waker::noop());
    let lock = Mutex::new(());
    let changed = Condvar::new();
    let mut wait = || {
        let mut wait = Box::pin(changed.wait(lock.try_lock().unwrap()));
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        wait
    };
    let selected = wait();
    assert!(changed.notify_one());
    assert_eq!(changed.notify_all(), 0);
    let mut second = wait();
    let mut third = wait();
    drop(selected);
    // The forwarded notification can itself be forwarded after a broadcast
    // that has nobody else to wake.
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_ready());
    assert!(third
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());

    // A waiter woken by a broadcast forwards nothing.
    assert_eq!(changed.notify_all(), 1);
    let mut late = std::pin::pin!(changed.wait(lock.try_lock().unwrap()));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(late.as_mut().poll(&mut cx).is_pending());
    drop(third);
    assert!(late.as_mut().poll(&mut cx).is_pending());
    assert!(changed.notify_one());
}

#[test]
fn cancelling_a_reserved_reacquisition_transfers_both_rights_on_unwind() {
    struct Observer(AtomicUsize, bool);
    impl std::task::Wake for Observer {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
            if self.1 {
                panic!("mutex handoff");
            }
        }
    }

    let lock = Mutex::new(5);
    let changed = Condvar::new();
    let mut first = Box::pin(changed.wait(lock.try_lock().unwrap()));
    assert!(poll(first.as_mut()).is_pending());
    let mut second = std::pin::pin!(changed.wait(lock.try_lock().unwrap()));
    let notice = Arc::new(Observer(AtomicUsize::new(0), false));
    let waker = Waker::from(notice.clone());
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());

    let held = lock.try_lock().unwrap();
    assert!(changed.notify_one());
    assert!(poll(first.as_mut()).is_pending());
    let mut contender = std::pin::pin!(lock.lock());
    let turn = Arc::new(Observer(AtomicUsize::new(0), true));
    let waker = Waker::from(turn.clone());
    assert!(contender
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(held);
    assert!(lock.try_lock().is_none());

    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(first)));
    assert_eq!(
        failure.unwrap_err().downcast_ref::<&str>(),
        Some(&"mutex handoff")
    );
    assert_eq!(turn.0.load(Ordering::Relaxed), 1);
    assert_eq!(notice.0.load(Ordering::Relaxed), 1);
    assert!(!changed.notify_one());
    assert!(poll(second.as_mut()).is_pending());
    let Poll::Ready(mut owner) = poll(contender.as_mut()) else {
        panic!("lost mutex reservation")
    };
    *owner += 1;
    drop(owner);
    let Poll::Ready(successor) = poll(second.as_mut()) else {
        panic!("lost condition notification")
    };
    assert_eq!(*successor, 6);
}

#[test]
fn reserved_reacquisition_consumes_only_its_original_notification() {
    for single in [false, true] {
        let lock = Mutex::new(0);
        let changed = Condvar::new();
        let mut wait = Box::pin(changed.wait(lock.try_lock().unwrap()));
        assert!(poll(wait.as_mut()).is_pending());
        if single {
            assert!(changed.notify_one());
        }
        assert_eq!(changed.notify_all(), usize::from(!single));
        let mut late = std::pin::pin!(changed.wait(lock.try_lock().unwrap()));
        assert!(poll(late.as_mut()).is_pending());
        let mut holder = lock.try_lock().unwrap();
        *holder = 7;
        assert!(poll(wait.as_mut()).is_pending());
        drop(holder);
        assert!(lock.try_lock().is_none());
        let Poll::Ready(mut guard) = poll(wait.as_mut()) else {
            panic!("reserved reacquisition blocked");
        };
        assert_eq!(*guard, 7);
        *guard += 1;
        drop(wait);
        drop(guard);
        assert!(poll(late.as_mut()).is_pending());
        assert!(changed.notify_one());
        assert_eq!(*LocalExecutor::new().run_until(late), 8);
        assert!(!changed.notify_one());
    }
}

#[cfg(not(miri))]
fn isolated_child(name: &str) -> bool {
    if std::env::var_os("RITSU_SET_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env("RITSU_SET_CHILD", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return false;
    }
    true
}

struct Bomb(Arc<AtomicUsize>);
impl Drop for Bomb {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
        std::panic::panic_any(2u8);
    }
}

#[test]
fn cancelled_set_preserves_the_original_panic() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    #[cfg(not(miri))]
    if !isolated_child("cancelled_set_preserves_the_original_panic") {
        return;
    }

    fn check_send(_: &impl Send) {}
    let cell = OnceCell::new();
    for phase in 0..3 {
        for unwinding in [false, true] {
            let count = Arc::new(AtomicUsize::new(0));
            let mut first = Box::pin(cell.get_or_init(std::future::pending));
            assert!(poll(first.as_mut()).is_pending());
            let mut set = Box::pin(cell.set(Bomb(count.clone())));
            check_send(&set);
            if phase != 0 {
                assert!(poll(set.as_mut()).is_pending());
            }
            let mut next = std::pin::pin!(cell.get_or_init(|| async { panic_any(3u8) }));
            assert!(poll(next.as_mut()).is_pending());
            let mut owner = Some(first);
            if phase == 2 {
                drop(owner.take());
            }
            let error = catch_unwind(AssertUnwindSafe(move || {
                let _cancelled = set;
                if unwinding {
                    panic_any(1u8);
                }
            }))
            .unwrap_err();
            let code = *error.downcast::<u8>().unwrap();
            assert_eq!(code, if unwinding { 1 } else { 2 });
            assert_eq!(count.load(Ordering::Relaxed), 1);
            drop(owner);
            assert!(cell.get().is_none());
            let chosen = catch_unwind(AssertUnwindSafe(|| {
                let _ = poll(next.as_mut());
            }))
            .unwrap_err();
            assert_eq!(*chosen.downcast::<u8>().unwrap(), 3);
        }
    }
}

fn cancel_init<F: Future + Send>(future: F, polled: bool, unwinding: bool) {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    let mut call = Box::pin(future);
    if polled {
        assert!(poll(call.as_mut()).is_pending());
    }
    let error = catch_unwind(AssertUnwindSafe(move || {
        let _cancelled = call;
        if unwinding {
            panic_any(1u8);
        }
    }))
    .unwrap_err();
    let code = *error.downcast::<u8>().unwrap();
    assert_eq!(code, if unwinding { 1 } else { 2 });
}

fn exercise_init(started: bool) {
    for fallible in [false, true] {
        for unwinding in [false, true] {
            for queued in [false, true] {
                if started && queued {
                    continue;
                }
                let cell = OnceCell::new();
                let count = Arc::new(AtomicUsize::new(0));
                let input = Bomb(count.clone());
                {
                    let mut other = std::pin::pin!(cell.get_or_init(std::future::pending));
                    if queued {
                        assert!(poll(other.as_mut()).is_pending());
                    }
                    let init = move || async move {
                        std::future::pending::<()>().await;
                        drop(input);
                        1
                    };
                    if fallible {
                        let call = cell.get_or_try_init(|| async { Ok::<_, ()>(init().await) });
                        cancel_init(call, started || queued, unwinding);
                    } else {
                        cancel_init(cell.get_or_init(init), started || queued, unwinding);
                    }
                }
                assert_eq!(count.load(Ordering::Relaxed), 1);
                assert!(cell.get().is_none());
                let mut refill = std::pin::pin!(cell.set(7));
                assert_eq!(poll(refill.as_mut()), Poll::Ready(Ok(())));
                assert_eq!(cell.get(), Some(&7));
            }
        }
    }
}

#[test]
fn cancelled_initializer_closure_keeps_outer_failure() {
    #[cfg(not(miri))]
    if !isolated_child("cancelled_initializer_closure_keeps_outer_failure") {
        return;
    }
    exercise_init(false);
}

#[test]
fn cancelled_initializer_future_keeps_outer_failure() {
    #[cfg(not(miri))]
    if !isolated_child("cancelled_initializer_future_keeps_outer_failure") {
        return;
    }
    exercise_init(true);
}

#[test]
fn cancelled_predicate_keeps_outer_failure_and_forwards_selection() {
    #[cfg(not(miri))]
    if !isolated_child("cancelled_predicate_keeps_outer_failure_and_forwards_selection") {
        return;
    }
    for phase in 0..4 {
        for unwinding in [false, true] {
            let count = Arc::new(AtomicUsize::new(0));
            let lock = Mutex::new(7);
            let condition = Condvar::new();
            let input = Bomb(count.clone());
            let wait = condition.wait_while(lock.try_lock().unwrap(), move |value| {
                std::hint::black_box(&input);
                *value == 7
            });
            if phase < 2 {
                cancel_init(wait, phase == 1, unwinding);
            } else {
                let mut first = Box::pin(wait);
                assert!(poll(first.as_mut()).is_pending());
                let mut second = std::pin::pin!(condition.wait(lock.try_lock().unwrap()));
                assert!(poll(second.as_mut()).is_pending());
                let held = lock.try_lock().unwrap();
                assert!(condition.notify_one());
                assert!(poll(first.as_mut()).is_pending());
                let mut held = Some(held);
                if phase == 3 {
                    drop(held.take());
                    assert!(lock.try_lock().is_none());
                }
                cancel_init(first, false, unwinding);
                drop(held);
                let Poll::Ready(guard) = poll(second.as_mut()) else {
                    panic!("selected cancellation lost the successor");
                };
                assert_eq!(*guard, 7);
            }
            assert_eq!(count.load(Ordering::Relaxed), 1);
            assert!(!condition.notify_one());
            assert_eq!(*lock.try_lock().unwrap(), 7);
        }
    }
}

#[test]
fn completed_initializer_cleanup_keeps_the_first_failure() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    #[cfg(not(miri))]
    if !isolated_child("completed_initializer_cleanup_keeps_the_first_failure") {
        return;
    }

    struct Work(Option<Bomb>);

    impl Future for Work {
        type Output = Bomb;

        fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Bomb> {
            Poll::Ready(self.0.take().unwrap())
        }
    }

    impl Drop for Work {
        fn drop(&mut self) {
            assert!(self.0.is_none());
            panic_any(1u8);
        }
    }

    let count = Arc::new(AtomicUsize::new(0));
    let cell = OnceCell::new();
    let error = catch_unwind(AssertUnwindSafe(|| {
        let mut init = std::pin::pin!(cell.get_or_init(|| Work(Some(Bomb(count.clone())))));
        let _ = poll(init.as_mut());
    }))
    .unwrap_err();
    assert_eq!(*error.downcast::<u8>().unwrap(), 1);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert!(cell.get().is_none());
    let mut next = std::pin::pin!(cell.get_or_try_init(|| async { Err(7) }));
    assert!(matches!(poll(next.as_mut()), Poll::Ready(Err(7))));
}

#[test]
fn completed_initializer_cleanup_precedes_plain_publication() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    struct Work;
    impl Future for Work {
        type Output = usize;

        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<usize> {
            Poll::Ready(42)
        }
    }
    impl Drop for Work {
        fn drop(&mut self) {
            panic_any(1u8);
        }
    }

    let cell = OnceCell::new();
    let error = catch_unwind(AssertUnwindSafe(|| {
        let mut init = std::pin::pin!(cell.get_or_init(|| Work));
        let _ = poll(init.as_mut());
    }))
    .unwrap_err();
    assert_eq!(*error.downcast::<u8>().unwrap(), 1);
    assert!(cell.get().is_none());
    let mut refill = std::pin::pin!(cell.set(7));
    assert_eq!(poll(refill.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(cell.get(), Some(&7));
}

#[test]
fn notification_inside_guard_release_precedes_the_first_condition_observer() {
    use std::task::Wake;

    struct NotifyOnGrant {
        condition: Arc<Condvar>,
        single: bool,
        count: AtomicUsize,
    }
    impl Wake for NotifyOnGrant {
        fn wake(self: Arc<Self>) {
            let sent = if self.single {
                usize::from(self.condition.notify_one())
            } else {
                self.condition.notify_all()
            };
            self.count.fetch_add(sent, Ordering::Relaxed);
        }
    }

    for single in [true, false] {
        let lock = Mutex::new(42);
        let condition = Arc::new(Condvar::new());
        let grant = Arc::new(NotifyOnGrant {
            condition: condition.clone(),
            single,
            count: AtomicUsize::new(0),
        });
        let trigger = Waker::from(grant.clone());
        let mut cx = Context::from_waker(&trigger);
        let guard = lock.try_lock().unwrap();
        let mut next = std::pin::pin!(lock.lock());
        assert!(next.as_mut().poll(&mut cx).is_pending());
        let mut first = Box::pin(condition.wait(guard));
        assert!(poll(first.as_mut()).is_pending());
        assert_eq!(grant.count.load(Ordering::Relaxed), 1);
        let Poll::Ready(guard) = poll(next.as_mut()) else {
            panic!("missing handoff");
        };

        // A later arrival releases the mutex to the first waiter. The
        // first still owns its original selection until it polls again.
        let mut late = std::pin::pin!(condition.wait(guard));
        assert!(poll(late.as_mut()).is_pending());
        assert!(lock.try_lock().is_none());
        drop(first);
        if !single {
            assert!(poll(late.as_mut()).is_pending());
            assert!(condition.notify_one());
        }
        let Poll::Ready(guard) = poll(late.as_mut()) else {
            panic!("notification lost across first poll");
        };
        assert_eq!(*guard, 42);
        assert!(!condition.notify_one());
    }
}

#[test]
fn committed_value_and_turn_survive_failing_callbacks() {
    use std::{
        panic::{catch_unwind, panic_any, AssertUnwindSafe},
        task::Wake,
    };

    #[cfg(not(miri))]
    if !isolated_child("committed_value_and_turn_survive_failing_callbacks") {
        return;
    }

    type History = Arc<std::sync::Mutex<Vec<(u8, Option<usize>)>>>;
    struct ReadOnWake {
        cell: Arc<OnceCell<usize>>,
        id: u8,
        log: History,
    }
    impl Wake for ReadOnWake {
        fn wake(self: Arc<Self>) {
            let seen = self.cell.get().copied();
            self.log.lock().unwrap().push((self.id, seen));
            if self.id != 4 {
                panic_any(self.id);
            }
        }
    }

    let cell = Arc::new(OnceCell::new());
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let wakers = [1, 2, 3, 4].map(|id| {
        Waker::from(Arc::new(ReadOnWake {
            cell: cell.clone(),
            id,
            log: log.clone(),
        }))
    });
    let mut first = std::pin::pin!(cell.wait());
    let mut later = std::pin::pin!(cell.wait());
    let mut a = Context::from_waker(&wakers[0]);
    let mut b = Context::from_waker(&wakers[1]);
    assert!(first.as_mut().poll(&mut a).is_pending());
    assert!(later.as_mut().poll(&mut b).is_pending());

    let (send, recv) = ritsu::channel::oneshot::channel();
    let mut init = std::pin::pin!(cell.get_or_init(|| async { recv.await.unwrap() }));
    assert!(poll(init.as_mut()).is_pending());
    let mut selected = Box::pin(cell.set(1));
    let mut next = std::pin::pin!(cell.set(2));
    let mut c = Context::from_waker(&wakers[2]);
    let mut d = Context::from_waker(&wakers[3]);
    assert!(selected.as_mut().poll(&mut c).is_pending());
    assert!(next.as_mut().poll(&mut d).is_pending());
    send.send(42).unwrap();
    let error = catch_unwind(AssertUnwindSafe(|| poll(init.as_mut()))).unwrap_err();
    assert_eq!(*error.downcast::<u8>().unwrap(), 1);
    assert_eq!(poll(first.as_mut()), Poll::Ready(&42));
    assert_eq!(poll(later.as_mut()), Poll::Ready(&42));
    drop(selected);
    assert_eq!(poll(next.as_mut()), Poll::Ready(Err(2)));
    assert_eq!(*log.lock().unwrap(), [1, 2, 3, 4].map(|id| (id, Some(42))));
}
