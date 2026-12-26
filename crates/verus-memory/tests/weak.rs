use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use verus_memory::{StrongWithWeak, Weak};

struct Enter {
    callback: Mutex<Option<Weak<Enter>>>,
    drops: Arc<AtomicUsize>,
}
impl Drop for Enter {
    fn drop(&mut self) {
        let handle = self.callback.get_mut().unwrap().take().unwrap();
        assert!(handle.upgrade().is_none());
        self.drops.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn reentrant_drop_sees_closed_anchor_and_releases_cycle() {
    let drops = Arc::new(AtomicUsize::new(0));
    let owner = StrongWithWeak::new(Enter {
        callback: Mutex::new(None),
        drops: drops.clone(),
    });
    let handle = owner.downgrade();
    *owner.callback.lock().unwrap() = Some(handle.clone());
    let acquired = handle.upgrade().unwrap();
    drop(owner);
    assert_eq!(drops.load(Ordering::Relaxed), 0);
    drop(acquired);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert!(handle.upgrade().is_none());
}

#[test]
fn dropping_weak_handles_does_not_affect_owners() {
    let value = 41;
    let a = StrongWithWeak::new(&value);
    let b = a.clone();
    let w = b.downgrade();
    drop(w);
    drop(a);
    assert_eq!(**b, 41);
    let w = b.downgrade();
    let remote = w.clone();
    std::thread::scope(|s| {
        let reader = s.spawn(move || {
            for _ in 0..if cfg!(miri) { 4 } else { 4096 } {
                let Some(lease) = remote.upgrade() else { break };
                let sibling = lease.clone();
                assert_eq!(**sibling, 41);
            }
        });
        drop(b);
        reader.join().unwrap();
    });
    assert!(w.upgrade().is_none());
}

#[test]
fn unwinding_payload_does_not_poison_surviving_weak_handle() {
    struct Panic;
    impl Drop for Panic {
        fn drop(&mut self) {
            panic!("payload failed")
        }
    }
    let a = StrongWithWeak::new(Panic);
    let weak = a.downgrade();
    assert!(std::panic::catch_unwind(|| drop(a)).is_err());
    assert!(weak.upgrade().is_none());
}
