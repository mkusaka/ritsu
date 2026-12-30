use ritsu::sync::RwLock;
use std::{
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

struct Probe(Arc<RwLock<()>>, AtomicUsize);
impl Wake for Probe {
    fn wake(self: Arc<Self>) {
        let _reader = self.0.try_read().expect("writer still held");
        if self.1.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("first reader");
        }
    }
}

#[test]
fn refreshed_readers_sharing_a_target_each_receive_a_request() {
    let lock = Arc::new(RwLock::new(()));
    let writer = lock.try_write().unwrap();
    let old = Arc::new(Probe(lock.clone(), AtomicUsize::new(0)));
    let current = Arc::new(Probe(lock.clone(), AtomicUsize::new(0)));
    let mut a = Box::pin(lock.read());
    let mut b = Box::pin(lock.read());
    for target in [&old, &current] {
        let w = Waker::from(target.clone());
        let mut cx = Context::from_waker(&w);
        assert!(a.as_mut().poll(&mut cx).is_pending());
        assert!(b.as_mut().poll(&mut cx).is_pending());
    }
    let failure = catch_unwind(AssertUnwindSafe(|| drop(writer))).unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"first reader"));
    assert_eq!(old.1.load(Ordering::SeqCst), 0);
    assert_eq!(current.1.load(Ordering::SeqCst), 2);
    drop(a);
    assert!(lock.try_write().is_none());
    drop(b);
    assert!(lock.try_write().is_some());
}
