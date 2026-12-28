use ritsu::sync::{RwLock, RwLockReadGuard};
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
fn a_cancelled_writer_leaves_the_next_one_waiting_for_the_reader() {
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
    // It is the first one now, but the reader is still there.
    assert_eq!(next.0.load(Ordering::Relaxed), 0);
    assert!(queued
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(active);
    assert_eq!(next.0.load(Ordering::Relaxed), 1);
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
        // The writer has left the queue, so nothing holds back a read.
        if self.lock.try_read().is_some() {
            self.called.fetch_add(2, Ordering::Relaxed);
        } else {
            self.called.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[test]
fn a_cancelled_writer_lets_readers_in_before_its_observer_is_gone() {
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
    assert_eq!(called.load(Ordering::Relaxed), 2);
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

type Pending<'a, G> = std::pin::Pin<Box<dyn Future<Output = G> + 'a>>;

/// Polls each call once and returns it with the count of its wakes.
fn waiting<'a, G>(
    calls: impl IntoIterator<Item = Pending<'a, G>>,
) -> Vec<(Pending<'a, G>, Arc<Calls>)> {
    let mut all = Vec::new();
    for mut call in calls {
        let count = Arc::new(Calls::default());
        let waker = Waker::from(count.clone());
        assert!(call
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        all.push((call, count));
    }
    all
}

#[test]
fn a_writer_lets_in_all_readers_up_to_the_next_writer() {
    let lock = RwLock::new(1);
    let writer = lock.try_write().unwrap();
    let mut reads = waiting((0..3).map(|_| Box::pin(lock.read()) as Pending<_>));
    let mut write = waiting([Box::pin(lock.write()) as Pending<_>]);
    let late = waiting([Box::pin(lock.read()) as Pending<_>]);
    drop(writer);
    let woken = |calls: &Arc<Calls>| calls.0.load(Ordering::Relaxed);
    assert_eq!([0, 1, 2].map(|n| woken(&reads[n].1)), [1; 3]);
    assert_eq!((woken(&write[0].1), woken(&late[0].1)), (0, 0));
    assert!(lock.try_read().is_none());
    // The first one is only kept, and the others read on.
    let mut cx = Context::from_waker(Waker::noop());
    let kept = reads.remove(0);
    for (mut read, _) in reads.drain(..) {
        assert!(read.as_mut().poll(&mut cx).is_ready());
    }
    // It still has a share, which it gives back without a poll.
    assert_eq!(woken(&write[0].1), 0);
    drop(kept);
    assert_eq!(woken(&write[0].1), 1);
    assert!(write[0].0.as_mut().poll(&mut cx).is_ready());
}

#[test]
fn a_write_that_gives_up_lets_the_readers_behind_it_go() {
    let lock = RwLock::new(1);
    let reader = lock.try_read().unwrap();
    let write = waiting([Box::pin(lock.write()) as Pending<_>]);
    let mut reads = waiting((0..2).map(|_| Box::pin(lock.read()) as Pending<_>));
    drop(write);
    let mut cx = Context::from_waker(Waker::noop());
    for (read, calls) in &mut reads {
        assert_eq!(calls.0.load(Ordering::Relaxed), 1);
        assert!(read.as_mut().poll(&mut cx).is_ready());
    }
    drop(reader);
}

#[test]
fn a_kept_read_keeps_nothing_from_new_readers() {
    let lock = RwLock::new(1);
    let writer = lock.try_write().unwrap();
    let kept = waiting([Box::pin(lock.read()) as Pending<_>]);
    drop(writer);
    assert!(lock.try_read().is_some());
    let mut cx = Context::from_waker(Waker::noop());
    let mut read = Box::pin(lock.read());
    assert!(read.as_mut().poll(&mut cx).is_ready());
    assert!(lock.try_write().is_none());
    drop((kept, read));
    assert!(lock.try_write().is_some());
}

/// There is no poisoning, and the next ones see what the writer left.
#[test]
fn a_writer_that_panics_lets_the_readers_in() {
    let lock = RwLock::new(1);
    let mut writer = Some(lock.try_write().unwrap());
    let mut reads = waiting((0..2).map(|_| Box::pin(lock.read()) as Pending<RwLockReadGuard<i32>>));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut guard = writer.take().unwrap();
        *guard = 2;
        panic!("while writing");
    }));
    assert!(result.is_err());
    let mut cx = Context::from_waker(Waker::noop());
    for (read, _) in &mut reads {
        let std::task::Poll::Ready(guard) = read.as_mut().poll(&mut cx) else {
            panic!("the lock stayed closed");
        };
        assert_eq!(*guard, 2);
    }
}
