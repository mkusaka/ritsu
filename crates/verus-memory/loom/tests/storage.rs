use loom::{sync, thread};
use sync::Arc;
mod storage {
    include!("../../src/storage.rs");
}
use storage::{Arena, Key};
mod slab {
    include!("../../src/slab.rs");
}
use slab::ConcurrentSlab;

#[test]
fn retain_racing_retirement() {
    loom::model(|| {
        let slab = Arc::new(ConcurrentSlab::new());
        let key = slab.insert(Arc::new(7));
        assert_eq!(slab.with(key, |v| **v), Some(7));
        let owner = slab.clone();
        let observing = thread::spawn(move || {
            if let Some(lease) = owner.acquire(key) {
                let copy = lease.clone();
                drop(lease);
                assert_eq!(**copy, 7);
            }
        });
        assert!(slab.retire(key));
        observing.join().unwrap();
        assert_eq!(slab.occupied(), 0);
        assert!(slab.acquire(key).is_none());
        let next = slab.insert(Arc::new(8));
        assert_ne!(next, key);
        assert!(slab.retire(next));
    });
}

#[test]
fn arena_reuse() {
    let mut arena = Arena::new();
    assert!(arena.is_empty());
    let key = arena.insert(9);
    assert_eq!(arena.remove(key), Some(9));
    assert_eq!(storage::physical(1, 1, 2), 0);
}
