//! Ordering at callbacks that may unwind, reenter or block.
use ritsu::{
    channel::{broadcast, pipe::pipe, priority},
    future::{shared, FutureSet},
    io::{AsyncRead, BufferPool},
    sync::{Barrier, CountdownLatch},
};
use std::{
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[test]
fn shutdown_closes_admission_before_waking_waiters() {
    use ritsu::runtime::{SpawnErrorKind, Spawner};
    use std::{sync::mpsc, time::Duration};
    const LIMIT: Duration = Duration::from_secs(5);
    struct Retry(Spawner, AtomicBool, mpsc::Sender<()>);
    impl Wake for Retry {
        fn wake(self: Arc<Self>) {
            let closed =
                matches!(self.0.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Closed);
            self.1.store(closed, Ordering::SeqCst);
            let _ = self.2.send(());
        }
    }
    let rt = ritsu::Runtime::new(1, 1).unwrap();
    // Hold the only slot until the admission callback releases this poll.
    let (release, wait_for_wake) = mpsc::channel();
    let (started, running) = mpsc::channel();
    let (done, observed) = mpsc::channel();
    let _full = rt
        .spawn(async move {
            started.send(()).unwrap();
            done.send(wait_for_wake.recv_timeout(LIMIT)).unwrap();
        })
        .unwrap();
    running.recv_timeout(LIMIT).unwrap();
    let spawner = rt.spawner();
    let retry = Arc::new(Retry(spawner.clone(), AtomicBool::new(false), release));
    let waker = Waker::from(retry.clone());
    let mut wait = std::pin::pin!(spawner.spawn_wait(async {}));
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(rt);
    observed
        .try_recv()
        .unwrap()
        .expect("wake before joining the worker");
    assert!(retry.1.load(Ordering::SeqCst));
}

struct Hostile;
// Waker::noop() has no destructor to exercise during unwinding.
#[allow(clippy::manual_noop_waker)]
impl Wake for Hostile {
    fn wake(self: Arc<Self>) {}
}
impl Drop for Hostile {
    fn drop(&mut self) {
        panic!("retired");
    }
}

fn retire(wait: impl Future, cancel: bool) {
    let mut wait = Box::pin(wait);
    let observer = Waker::from(Arc::new(Hostile));
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&observer))
        .is_pending());
    drop(observer);
    let panic = catch_unwind(AssertUnwindSafe(|| {
        if cancel {
            drop(wait);
        } else {
            let _ = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        }
    }))
    .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"retired"));
}

#[test]
fn buffer_replacement_unlocks_before_retiring() {
    let pool = BufferPool::new(1, 1).unwrap();
    let held = pool.try_acquire().unwrap();
    retire(pool.acquire(), false);
    drop(held);
    assert_eq!(pool.available(), 1);
}

#[test]
fn buffer_cancellation_unlocks_before_retiring() {
    let pool = BufferPool::new(1, 1).unwrap();
    let held = pool.try_acquire().unwrap();
    retire(pool.acquire(), true);
    drop(held);
    assert_eq!(pool.available(), 1);
}

#[test]
fn pipe_replacement_unlocks_before_retiring() {
    let (mut reader, _writer) = pipe(1);
    retire(reader.read(&mut [0]), false);
    drop(reader);
}

#[test]
fn barrier_replacement_unlocks_before_retiring() {
    let barrier = Barrier::new(2);
    retire(barrier.wait(), false);
    assert!(std::pin::pin!(barrier.wait())
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
}

#[test]
fn latch_replacement_unlocks_before_retiring() {
    let latch = CountdownLatch::new(1);
    retire(latch.wait(), false);
    assert!(latch.count_down());
}

#[derive(Default)]
struct Signal {
    notified: AtomicBool,
    dropped_after_wake: AtomicBool,
}
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.notified.store(true, Ordering::SeqCst);
    }
}

struct CheckWake(Arc<Signal>);
impl Drop for CheckWake {
    fn drop(&mut self) {
        let notified = self.0.notified.load(Ordering::SeqCst);
        self.0.dropped_after_wake.store(notified, Ordering::SeqCst);
    }
}

#[test]
fn broadcast_wakes_before_eviction() {
    let (tx, _slow) = broadcast::channel(1);
    let signal = Arc::new(Signal::default());
    assert!(tx.send(Some(CheckWake(signal.clone()))).is_ok());
    let mut fast = tx.subscribe();
    let mut wait = std::pin::pin!(fast.recv());
    let waker = Waker::from(signal.clone());
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    assert!(tx.send(None).is_ok());
    assert!(signal.dropped_after_wake.load(Ordering::SeqCst));
}

#[test]
fn priority_wakes_blocked_sender_before_discard() {
    let (tx, rx) = priority::bounded(1);
    let signal = Arc::new(Signal::default());
    assert!(tx.try_send(0, Some(CheckWake(signal.clone()))).is_ok());
    let mut wait = std::pin::pin!(tx.send(0, None));
    let waker = Waker::from(signal.clone());
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(rx);
    assert!(signal.dropped_after_wake.load(Ordering::SeqCst));
}

#[test]
fn empty_set_releases_parent_before_child_destructor_panics() {
    let mut set = FutureSet::new();
    let bomb = Hostile;
    set.push(std::future::poll_fn(move |_| {
        let _keep = &bomb;
        std::task::Poll::Ready(())
    }));
    let parent = Arc::new(Signal::default());
    let weak = Arc::downgrade(&parent);
    let waker = Waker::from(parent);
    let result = catch_unwind(AssertUnwindSafe(|| {
        set.poll_next(&mut Context::from_waker(&waker))
    }));
    assert_eq!(result.unwrap_err().downcast_ref::<&str>(), Some(&"retired"));
    drop(waker);
    assert!(weak.upgrade().is_none());
}

#[test]
fn shared_protects_child_before_retiring_replaced_observer() {
    let child = std::cell::OnceCell::new();
    let slot = &child;
    let bomb = Hostile;
    let mut first = Box::pin(shared(std::future::poll_fn(move |cx| {
        let _keep = &bomb;
        slot.get_or_init(|| cx.waker().clone());
        std::task::Poll::<()>::Pending
    })));
    let mut second = first.clone();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    let old = Waker::from(Arc::new(Hostile));
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(&old))
        .is_pending());
    drop(old);
    // The first clone is selected, but the second takes the notification.
    child.get().unwrap().wake_by_ref();
    let panic = catch_unwind(AssertUnwindSafe(|| second.as_mut().poll(&mut cx))).unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"retired"));
}
