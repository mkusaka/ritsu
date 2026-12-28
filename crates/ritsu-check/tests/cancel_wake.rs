use ritsu::sync::{Mutex, RwLock, Semaphore};
use ritsu_check::hostile::{Gate, Pace, When};
use std::{
    future::Future,
    sync::mpsc,
    task::Context,
    thread,
    time::{Duration, Instant},
};

fn check_handoff(first: impl Future + Send, next: impl Future, release: impl FnOnce() + Send) {
    const LIMIT: Duration = Duration::from_secs(10);
    let blocked = Gate::threads();
    let called = Gate::threads();
    let mut first = Box::pin(first);
    let mut next = Box::pin(next);
    thread::scope(|scope| {
        struct Open(Gate);
        impl Drop for Open {
            fn drop(&mut self) {
                self.0.open();
            }
        }
        let _open = Open(blocked.clone());
        let waker = blocked.waker(When::Dropped, Pace::Stops);
        assert!(first
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(waker);
        let waker = called.waker(When::Called, Pace::Slow(0));
        assert!(next
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        scope.spawn(move || drop(first));
        let deadline = Instant::now() + LIMIT;
        while blocked.reached() == 0 {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        // A queued mutex or permit waiter has no grant to forward. The holder
        // must be able to release even if retirement accidentally keeps the lock.
        let (done, released) = mpsc::channel();
        scope.spawn(move || {
            release();
            let _ = done.send(());
        });
        released.recv_timeout(LIMIT).unwrap();
        assert_eq!(called.reached(), 1);
    });
    assert!(next
        .as_mut()
        .poll(&mut Context::from_waker(std::task::Waker::noop()))
        .is_ready());
}

#[test]
fn cancelling_writer_unblocks_reader_before_retirement() {
    let lock = RwLock::new(());
    let reader = lock.try_read().unwrap();
    check_handoff(lock.write(), lock.read(), || {});
    drop(reader);
}

#[test]
fn mutex_release_bypasses_retiring_waiter() {
    let lock = Mutex::new(());
    let held = lock.try_lock().unwrap();
    check_handoff(lock.lock(), lock.lock(), || drop(held));
}

#[test]
fn permit_release_bypasses_retiring_waiter() {
    let pool = Semaphore::new(1);
    let held = pool.try_acquire().unwrap();
    check_handoff(pool.acquire(), pool.acquire(), || drop(held));
}
