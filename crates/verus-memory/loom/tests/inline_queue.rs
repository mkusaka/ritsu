#![cfg(all(target_has_atomic = "64", target_has_atomic = "8"))]
use loom::{sync, thread};
use sync::Arc;
mod slot {
    include!("support/slot.rs");
}
use slot::AtomicSlot;
#[allow(dead_code)]
mod box_queue {
    include!("../../src/box_queue.rs");
}
mod inline_queue {
    include!("../../src/inline_queue.rs");
}
use inline_queue::InlineQueue;

#[test]
fn close_during_staging_returns_or_drains_original() {
    loom::model(|| {
        let q = Arc::new(InlineQueue::new());
        assert_eq!(InlineQueue::<usize>::CAPACITY, 7);
        let peer = q.clone();
        let send = thread::spawn(move || peer.try_push(7));
        q.close();
        let rejected = send.join().unwrap().err();
        assert!(q.is_closed());
        assert_eq!(q.try_steal(), None);
        assert_eq!(q.try_steal_oldest(), None);
        assert_eq!(q.try_push_local(9), Err(9));
        assert_eq!(q.len(), usize::from(rejected.is_none()));
        assert_eq!(rejected.or_else(|| q.try_pop()), Some(7));
        assert!(q.is_empty());
    });
}

#[test]
fn competing_claims_do_not_access_busy_cells() {
    loom::model(|| {
        let q = Arc::new(InlineQueue::new());
        q.try_push(3).unwrap();
        let peer = q.clone();
        let take = thread::spawn(move || peer.try_steal_oldest());
        let local = q.try_pop();
        q.try_push_local(4).unwrap();
        let remote = take.join().unwrap();
        assert_eq!(local.is_some(), remote.is_none());
        assert_eq!(local.or(remote), Some(3));
        assert_eq!(q.try_pop(), Some(4));
        assert!(q.is_empty());
    });
}
