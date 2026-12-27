#![cfg(all(target_has_atomic = "64", target_has_atomic = "8"))]
use loom::{sync, thread};
use sync::Arc;
#[allow(dead_code)]
mod atomic_slot {
    include!("support/slot.rs");
}
#[allow(dead_code)]
mod box_queue {
    include!("../../src/box_queue.rs");

    type PausedCell<T> = super::atomic_slot::LeasedSlot<Box<T>>;
    include!("support/paused.rs");

    pub(super) fn free_mask<C>(transport: &Transport<C>) -> u8 {
        transport.free.load(Ordering::Acquire)
    }
}
mod inline_queue {
    macro_rules! inline_queue_items {
        ($($item:item)*) => { $($item)* };
    }
    include!("../../src/inline_queue.rs");

    type ClaimedQueue = InlineQueue<Box<u8>>;
    include!("support/claimed.rs");

    pub(super) fn stop_tickets<T>(q: &InlineQueue<T>) -> bool {
        q.0.fifo.close()
    }

    pub(super) fn mask<T>(q: &InlineQueue<T>) -> u8 {
        super::box_queue::free_mask(&q.0)
    }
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

#[test]
fn final_movable_slot_reuses_both_mask_and_ticket_after_steal() {
    use sync::atomic::{AtomicUsize, Ordering::Relaxed};
    loom::model(|| {
        let q = Arc::new(InlineQueue::new());
        for i in 0..6 {
            q.try_push_local(i).unwrap();
        }
        q.try_push(6).unwrap();
        let published = Arc::new(AtomicUsize::new(0));
        let peer = q.clone();
        let marker = published.clone();
        let steal = thread::spawn(move || {
            marker.store(1, Relaxed);
            assert_eq!(peer.try_steal(), Some(6));
        });
        // No other mask bit can return. A successful publication restores
        // the exact prior packed word, but its task must be the new one.
        let attempt = q.try_push(7);
        if attempt.is_ok() {
            assert_eq!(published.load(Relaxed), 1);
        }
        steal.join().unwrap();
        if let Err(value) = attempt {
            assert_eq!(value, 7);
            q.try_push(value).unwrap();
        }
        assert_eq!(q.try_steal_oldest(), Some(7));
        assert_eq!(q.try_steal(), None);
        for i in 0..6 {
            assert_eq!(q.try_pop(), Some(i));
        }
    });
}

#[test]
fn helper_seal_races_inline_rollback_and_owner_return() {
    loom::model(|| {
        let q = Arc::new(InlineQueue::new());
        q.try_push_local(1).unwrap();
        q.try_push(2).unwrap();

        // The first closer stops before the mask seal. A producer may
        // still reserve an inline cell, but cannot publish its ticket.
        assert!(inline_queue::stop_tickets(&q));
        assert_eq!(inline_queue::mask(&q), 0b0111_1100);
        let peer = q.clone();
        let helper = thread::spawn(move || peer.close());
        assert_eq!(q.try_push(3), Err(3));
        assert_eq!(q.try_pop(), Some(1));
        assert!(!helper.join().unwrap());

        assert_eq!(inline_queue::mask(&q), 0b1111_1101);
        assert!(q.try_steal_oldest().is_none());
        assert!(q.try_steal().is_none());
        assert_eq!(q.try_pop(), Some(2));
        assert_eq!(inline_queue::mask(&q), 255);
        assert_eq!(q.try_push_local(4), Err(4));
    });
}
