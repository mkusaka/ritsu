use ritsu::sync::RwLock;
use std::{
    future::Future,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Calls(AtomicUsize);
impl Wake for Calls {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn only_last_reader_wakes_the_latest_writer_observer() {
    let lock = RwLock::new(3);
    let first = lock.try_read().unwrap();
    let last = lock.try_read().unwrap();
    let old = Arc::new(Calls::default());
    let latest = Arc::new(Calls::default());
    let mut writer = std::pin::pin!(lock.write());
    for callback in [&old, &latest] {
        let waker = Waker::from(callback.clone());
        assert!(writer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
    }
    drop(first);
    assert_eq!(latest.0.load(Ordering::Relaxed), 0);
    assert!(lock.try_read().is_none());
    drop(last);
    assert_eq!(old.0.load(Ordering::Relaxed), 0);
    assert_eq!(latest.0.load(Ordering::Relaxed), 1);
    let mut guard = ritsu::LocalExecutor::new().run_until(writer);
    *guard += 1;
    drop(guard);
    assert_eq!(*lock.try_read().unwrap(), 4);
}

#[test]
fn writer_cancellation_unregisters_before_handing_off_the_turn() {
    let lock = RwLock::new(7);
    let active = lock.try_read().unwrap();
    let old = Arc::new(Calls::default());
    let next = Arc::new(Calls::default());
    let mut queued = std::pin::pin!(lock.write());
    let waker = Waker::from(next.clone());
    {
        let mut draining = std::pin::pin!(lock.write());
        assert!(draining
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(old.clone())))
            .is_pending());
        assert!(queued
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
    }
    assert_eq!(next.0.load(Ordering::Relaxed), 1);
    assert!(queued
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(active);
    assert_eq!(next.0.load(Ordering::Relaxed), 2);
    assert_eq!(old.0.load(Ordering::Relaxed), 0);
    assert_eq!(*ritsu::LocalExecutor::new().run_until(queued), 7);
}

struct ReentrantDrop {
    lock: Arc<RwLock<usize>>,
    called: Arc<AtomicUsize>,
}
impl Wake for ReentrantDrop {
    fn wake(self: Arc<Self>) {
        self.called.fetch_add(10, Ordering::Relaxed);
    }
}
impl Drop for ReentrantDrop {
    fn drop(&mut self) {
        // The old observer is detached but the writer still owns its
        // permit. An immediate read would bypass the active turn.
        if self.lock.try_read().is_some() {
            self.called.fetch_add(2, Ordering::Relaxed);
        } else {
            self.called.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[test]
fn retiring_writer_observer_cannot_bypass_the_turnstile() {
    let lock = Arc::new(RwLock::new(7));
    let reader = lock.try_read().unwrap();
    let called = Arc::new(AtomicUsize::new(0));
    {
        let mut writer = std::pin::pin!(lock.write());
        let observer = Waker::from(Arc::new(ReentrantDrop {
            lock: lock.clone(),
            called: called.clone(),
        }));
        assert!(writer
            .as_mut()
            .poll(&mut Context::from_waker(&observer))
            .is_pending());
        drop(observer);
        assert_eq!(called.load(Ordering::Relaxed), 0);
    }
    assert_eq!(called.load(Ordering::Relaxed), 1);
    assert_eq!(*lock.try_read().unwrap(), 7);
    drop(reader);
    assert!(lock.try_write().is_some());
}

#[test]
fn retiring_a_reader_inside_writer_refresh_preserves_the_owned_successor() {
    use ritsu::sync::OwnedRwLockReadGuard;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    struct ReleaseOnDrop(Option<OwnedRwLockReadGuard<Vec<Arc<()>>>>);
    impl Wake for ReleaseOnDrop {
        fn wake(self: Arc<Self>) {
            panic!("a replaced registration must not be woken");
        }
    }
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            // The replacement is already installed. Finishing the final
            // reader must claim it before the original poll unwinds.
            drop(self.0.take());
            panic!("retiring writer observer");
        }
    }

    let marker = Arc::new(());
    let lock = Arc::new(RwLock::new(vec![marker.clone()]));
    let reader = lock.clone().try_read_owned().unwrap();
    let mut first = Box::pin(lock.clone().write_owned());
    let mut next = Box::pin(lock.clone().write_owned());
    let old = Waker::from(Arc::new(ReleaseOnDrop(Some(reader))));
    assert!(first
        .as_mut()
        .poll(&mut Context::from_waker(&old))
        .is_pending());
    drop(old);
    let calls = Arc::new(Calls::default());
    let successor = Arc::new(Calls::default());
    let replacement = Waker::from(calls.clone());
    let queued = Waker::from(successor.clone());
    assert!(next
        .as_mut()
        .poll(&mut Context::from_waker(&queued))
        .is_pending());

    let result = catch_unwind(AssertUnwindSafe(|| {
        first.as_mut().poll(&mut Context::from_waker(&replacement))
    }));
    assert_eq!(
        result.err().unwrap().downcast_ref::<&str>(),
        Some(&"retiring writer observer")
    );
    drop(first);
    assert_eq!(calls.0.load(Ordering::Relaxed), 1);
    assert_eq!(successor.0.load(Ordering::Relaxed), 1);
    assert!(lock.try_read().is_none());
    let mut guard = ritsu::LocalExecutor::new().run_until(next);
    guard.push(marker.clone());
    drop(lock);
    assert_eq!(Arc::strong_count(&marker), 3);
    drop(guard);
    assert_eq!(Arc::strong_count(&marker), 1);
}
