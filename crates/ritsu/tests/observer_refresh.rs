use ritsu::{
    channel::{self, oneshot, pipe::pipe, rendezvous},
    internal::AtomicWaker,
    io::AsyncRead,
    sync::{Barrier, Condvar, CountdownLatch, Mutex, RwLock},
};
use std::{
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

struct Hostile;
impl Wake for Hostile {
    fn wake(self: Arc<Self>) {
        panic!("hostile wake");
    }
}

#[test]
fn observer_returns_after_publication_and_abandonment() {
    for publish in [true, false] {
        let observer = AtomicWaker::new();
        observer.register(&Waker::from(Arc::new(Hostile)));
        let (tx, rx) = verus_memory::observed(observer);
        if publish {
            assert_eq!(tx.publish(7), Ok(()));
            assert_eq!(rx.try_take(), Ok(7));
        } else {
            drop(tx);
            assert_eq!(rx.try_take(), Err(verus_memory::TryTakeError::Closed));
        }
        assert!(rx.observer().take().is_none());
    }
}

struct LastReference(Arc<AtomicUsize>);
impl Wake for LastReference {
    fn wake(self: Arc<Self>) {
        drop(self);
    }
}
impl Drop for LastReference {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
        panic!("observer retirement");
    }
}

#[test]
fn reader_wake_panic_precedes_cancelled_writer_retirement() {
    let lock = RwLock::new(());
    let _held = lock.try_read().unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let mut writer = Box::pin(lock.write());
    let mut reader = std::pin::pin!(lock.read());
    let old = Waker::from(Arc::new(LastReference(drops.clone())));
    let next = Waker::from(Arc::new(Hostile));
    assert!(writer
        .as_mut()
        .poll(&mut Context::from_waker(&old))
        .is_pending());
    assert!(reader
        .as_mut()
        .poll(&mut Context::from_waker(&next))
        .is_pending());
    drop(old);
    let error = catch_unwind(AssertUnwindSafe(|| drop(writer))).unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"hostile wake"));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert!(reader
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_ready());
}

// Repoll during stack unwinding. The old registration owns the final
// strong reference and its destructor panics synchronously on replacement.
struct Refresh<'a, F: Future>(Pin<&'a mut F>);
impl<F: Future> Drop for Refresh<'_, F> {
    fn drop(&mut self) {
        let mut cx = Context::from_waker(Waker::noop());
        assert!(self.0.as_mut().poll(&mut cx).is_pending());
    }
}

fn replace(future: impl Future) {
    let mut future = std::pin::pin!(future);
    let drops = Arc::new(AtomicUsize::new(0));
    {
        let waker = Waker::from(Arc::new(LastReference(drops.clone())));
        let mut cx = Context::from_waker(&waker);
        assert!(future.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(drops.load(Ordering::Relaxed), 0);
    let error = catch_unwind(AssertUnwindSafe(|| {
        let _refresh = Refresh(future.as_mut());
        panic!("outer failure");
    }))
    .unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"outer failure"));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn pending_channel_replacements_preserve_unwind() {
    let (_tx, rx) = channel::bounded::<u8>(1);
    replace(rx.recv());
    let (_tx, rx) = oneshot::channel::<u8>();
    replace(rx);
    let (tx, rx) = rendezvous::channel();
    replace(tx.send(7));
    replace(rx.recv());
    let (mut reader, _writer) = pipe(1);
    replace(reader.read(&mut [0]));
}

#[test]
fn pending_lock_and_group_replacements_preserve_unwind() {
    replace(Barrier::new(2).wait());
    replace(CountdownLatch::new(1).wait());
    let mutex = Mutex::new(());
    let guard = mutex.try_lock().unwrap();
    replace(mutex.lock());
    replace(Condvar::new().wait(guard));
    let lock = RwLock::new(());
    let _read = lock.try_read().unwrap();
    replace(lock.write());
}
