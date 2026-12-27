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
    let last = handle.clone();
    drop(handle);
    assert!(last.upgrade().is_none());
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

    // Mix head, tail and interior releases on the closed anchor.
    let mut copies = vec![weak];
    for step in 0..if cfg!(miri) { 16 } else { 256 } {
        let index = (step * 17 + 2) % copies.len();
        assert!(copies[index].upgrade().is_none());
        if copies.len() == 1 || step % 3 != 2 {
            copies.push(copies[index].clone());
        } else {
            drop(copies.swap_remove(index));
        }
    }
    while let Some(last) = copies.pop() {
        assert!(last.upgrade().is_none());
    }
}

#[test]
fn racing_weak_owners_unwind_only_once_and_release_both_allocations() {
    struct Field(Arc<AtomicUsize>);
    impl Drop for Field {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    struct Payload {
        callback: Mutex<Option<Weak<Payload>>>,
        writes: [AtomicUsize; 2],
        field: Field,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            let handle = self.callback.get_mut().unwrap().take().unwrap();
            assert!(handle.upgrade().is_none());
            assert_eq!(self.writes[0].load(Ordering::Relaxed), 1);
            assert_eq!(self.writes[1].load(Ordering::Relaxed), 2);
            assert_eq!(self.field.0.load(Ordering::Relaxed), 0);
            panic!("final payload");
        }
    }
    let destroyed = Arc::new(AtomicUsize::new(0));
    let owner = StrongWithWeak::new(Payload {
        callback: Mutex::new(None),
        writes: [AtomicUsize::new(0), AtomicUsize::new(0)],
        field: Field(destroyed.clone()),
    });
    let weak = owner.downgrade();
    *owner.callback.lock().unwrap() = Some(weak.clone());
    let peer = weak.upgrade().unwrap();
    let run = |owner: StrongWithWeak<Payload>, index: usize| {
        owner.writes[index].store(index + 1, Ordering::Relaxed);
        std::panic::catch_unwind(|| drop(owner)).err()
    };
    let worker = std::thread::spawn(move || run(peer, 0));
    let local = run(owner, 1);
    let remote = worker.join().unwrap();
    assert_ne!(local.is_some(), remote.is_some());
    let panic = local.or(remote).unwrap();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"final payload"));
    assert_eq!(destroyed.load(Ordering::Relaxed), 1);
    assert!(weak.upgrade().is_none());
    drop(weak);
}

#[test]
fn cancelled_owner_rejects_late_observers_after_reentrant_drop() {
    use std::future::{pending, Future};
    use std::task::{Context, Waker};

    for polled in [false, true] {
        let drops = Arc::new(AtomicUsize::new(0));
        let source = StrongWithWeak::new(Enter {
            callback: Mutex::new(None),
            drops: drops.clone(),
        });
        *source.callback.lock().unwrap() = Some(source.downgrade());
        let mut observers: Vec<_> = (0..17).map(|_| source.downgrade()).collect();
        let mut task = Box::pin(async move {
            let peer = source.clone();
            drop(source);
            pending::<()>().await;
            drop(peer);
        });
        if polled {
            assert!(task
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        drop(task);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        while let Some(observer) = observers.pop() {
            assert!(observer.upgrade().is_none());
            assert!(observer.clone().upgrade().is_none());
        }
    }
}

#[cfg(target_has_atomic = "64")]
#[test]
fn cancelling_a_sealed_queue_keeps_only_the_upgraded_owner_alive() {
    use verus_memory::BoxQueue;

    struct Payload {
        callback: Mutex<Option<Weak<Payload>>>,
        drops: Arc<AtomicUsize>,
        fail: bool,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            let observer = self.callback.get_mut().unwrap().take().unwrap();
            assert!(observer.upgrade().is_none());
            assert_eq!(self.drops.fetch_add(1, Ordering::Relaxed), 0);
            if self.fail {
                panic!("queue unwind");
            }
        }
    }

    #[repr(align(128))]
    struct Job {
        _owner: StrongWithWeak<Payload>,
    }

    fn check<Q: std::panic::UnwindSafe>(
        queue: Q,
        push: impl Fn(&Q, Job) -> bool,
        close: impl Fn(&Q) -> bool,
    ) {
        let mut observers = Vec::new();
        for id in 0..7 {
            let drops = Arc::new(AtomicUsize::new(0));
            let owner = StrongWithWeak::new(Payload {
                callback: Mutex::new(None),
                drops: drops.clone(),
                fail: id == 2,
            });
            let observer = owner.downgrade();
            *owner.callback.lock().unwrap() = Some(observer.clone());
            observers.push((observer, drops));
            assert!(push(&queue, Job { _owner: owner }));
        }
        let survivor = observers[5].0.upgrade().unwrap();
        assert!(close(&queue));
        let panic = std::panic::catch_unwind(|| drop(queue)).unwrap_err();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"queue unwind"));
        for (id, (observer, drops)) in observers.iter().enumerate() {
            assert_eq!(observer.upgrade().is_some(), id == 5);
            assert_eq!(drops.load(Ordering::Relaxed), usize::from(id != 5));
        }
        drop(survivor);
        for (observer, drops) in observers {
            assert!(observer.upgrade().is_none());
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        }
    }

    check(
        BoxQueue::new(),
        |queue, job| queue.try_push_local(Box::new(job)).is_ok(),
        BoxQueue::close,
    );
    #[cfg(target_has_atomic = "8")]
    check(
        verus_memory::InlineQueue::new(),
        |queue, job| queue.try_push_local(job).is_ok(),
        verus_memory::InlineQueue::close,
    );
}

#[cfg(target_has_atomic = "64")]
#[test]
fn cancelled_upgrade_preserves_the_owner_in_a_sealed_queue() {
    use verus_memory::BoxQueue;

    for pinned in [false, true] {
        let drops = Arc::new(AtomicUsize::new(0));
        let owner = StrongWithWeak::new(Enter {
            callback: Mutex::new(None),
            drops: drops.clone(),
        });
        let observer = owner.downgrade();
        *owner.callback.lock().unwrap() = Some(observer.clone());

        let queue = BoxQueue::new();
        if pinned {
            assert!(queue.try_push_local(Box::new(owner)).is_ok());
        } else {
            assert!(queue.try_push(Box::new(owner)).is_ok());
        }
        assert!(queue.close());
        let remote = observer.clone();
        std::thread::spawn(move || drop(remote.upgrade().unwrap()))
            .join()
            .unwrap();
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        let survivor = observer.upgrade().unwrap();
        drop(queue);
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        drop(survivor);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        assert!(observer.upgrade().is_none());
    }
}

#[cfg(target_has_atomic = "64")]
#[test]
fn upgrades_survive_repeated_queued_predecessor_retirement() {
    use verus_memory::BoxQueue;

    let drops = Arc::new(AtomicUsize::new(0));
    let mut owner = StrongWithWeak::new(Enter {
        callback: Mutex::new(None),
        drops: drops.clone(),
    });
    let observer = owner.downgrade();
    *owner.callback.lock().unwrap() = Some(observer.clone());
    let address = std::ptr::from_ref(&*owner);

    for turn in 0..8 {
        let queue = BoxQueue::new();
        if turn & 1 == 0 {
            assert!(queue.try_push(Box::new(owner)).is_ok());
        } else {
            assert!(queue.try_push_local(Box::new(owner)).is_ok());
        }
        assert!(queue.close());
        let successor = observer.upgrade().unwrap();
        let held = &*successor;
        assert_eq!(address, std::ptr::from_ref(held));
        std::thread::spawn(move || {
            if turn & 2 != 0 {
                let detached = queue.try_pop().unwrap();
                let rejected = queue.try_push(detached).unwrap_err();
                drop(rejected);
            }
            drop(queue);
        })
        .join()
        .unwrap();
        assert_eq!(held.drops.load(Ordering::Relaxed), 0);
        owner = successor;
    }
    drop(owner);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert!(observer.upgrade().is_none());
}
