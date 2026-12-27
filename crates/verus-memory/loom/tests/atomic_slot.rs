use loom::{sync, thread};
use sync::Arc;
mod slot {
    include!("support/slot.rs");
}
use slot::AtomicSlot;

#[test]
fn two_publishers_transfer_one_value_and_return_the_other() {
    loom::model(|| {
        let cell = Arc::new(AtomicSlot::new());
        let remote = cell.clone();
        let worker = thread::spawn(move || remote.try_push(1u8));
        let local = cell.try_push(2u8);
        match (worker.join().unwrap(), local, cell.try_pop()) {
            (Ok(()), Err(2), Some(1)) | (Err(1), Ok(()), Some(2)) => {}
            _ => panic!("lost ownership"),
        }
        assert_eq!(cell.try_pop(), None);
    })
}

#[test]
fn consumer_racing_reuse_cannot_duplicate_or_overwrite() {
    loom::model(|| {
        let cell = Arc::new(AtomicSlot::new());
        cell.try_push(1u8).unwrap();
        let remote = cell.clone();
        let worker = thread::spawn(move || remote.try_pop());
        let first = cell.try_pop();
        let offered = cell.try_push(2u8);
        let second = worker.join().unwrap();
        let mut values = Vec::new();
        values.extend(first);
        values.extend(second);
        values.extend(offered.err());
        values.extend(cell.try_pop());
        values.sort();
        assert_eq!(values, [1, 2]);
        assert!(cell.try_pop().is_none());
    })
}

#[test]
fn full_hands_off_initialization_and_empty_hands_off_reuse() {
    use sync::atomic::{AtomicUsize, Ordering::Relaxed};
    loom::model(|| {
        let cell = Arc::new(AtomicSlot::new());
        let state = Arc::new(AtomicUsize::new(0));
        let read = state.clone();
        let rx = cell.clone();
        let consumer = thread::spawn(move || {
            if rx.try_pop().is_some() {
                assert_eq!(read.load(Relaxed), 1);
            }
        });
        state.store(1, Relaxed);
        cell.try_push(1u8).unwrap();
        consumer.join().unwrap();
    });

    loom::model(|| {
        let cell = Arc::new(AtomicSlot::new());
        cell.try_push(1u8).unwrap();
        let state = Arc::new(AtomicUsize::new(0));
        let read = state.clone();
        let tx = cell.clone();
        let producer = thread::spawn(move || {
            if tx.try_push(2u8).is_ok() {
                assert_eq!(read.load(Relaxed), 1);
            }
        });
        state.store(1, Relaxed);
        assert_eq!(cell.try_pop(), Some(1));
        producer.join().unwrap();
    });
}

#[test]
#[cfg(target_has_atomic = "64")]
fn private_transfer_hands_off_via_exclusive_lease() {
    use sync::atomic::{AtomicBool, Ordering};
    loom::model(|| {
        let cell = Arc::new(slot::LeasedSlot::default());
        let lease = Arc::new(AtomicBool::new(false));
        let peer = cell.clone();
        let guard = lease.clone();
        let sender = thread::spawn(move || {
            if !guard.swap(true, Ordering::Acquire) {
                let result = peer.exchange(Some(1));
                guard.store(false, Ordering::Release);
                result.unwrap_or_else(|x| x)
            } else {
                Some(1)
            }
        });
        let local = if !lease.swap(true, Ordering::Acquire) {
            let result = cell.exchange(Some(2));
            lease.store(false, Ordering::Release);
            result.unwrap_or_else(|x| x)
        } else {
            Some(2)
        };
        let remote = sender.join().unwrap();
        let winner = cell.exchange(None).unwrap().unwrap();
        assert_eq!(local.or(remote), Some(3 - winner));
        assert!(local.is_none() || remote.is_none());
        assert_eq!(cell.exchange(None), Err(None));
    });
}

#[test]
fn rejected_drop_races_a_claim_and_refills_once() {
    use sync::atomic::{AtomicUsize, Ordering};

    struct Item {
        bit: usize,
        drops: Arc<AtomicUsize>,
        reenter: Option<Arc<AtomicSlot<Self>>>,
    }

    impl Drop for Item {
        fn drop(&mut self) {
            let before = self.drops.fetch_or(self.bit, Ordering::Relaxed);
            assert_eq!(before & self.bit, 0);
            if let Some(slot) = self.reenter.take() {
                drop(slot.try_pop());
                let next = Item {
                    bit: 4,
                    drops: self.drops.clone(),
                    reenter: None,
                };
                drop(slot.try_push(next));
            }
        }
    }

    loom::model(|| {
        let slot = Arc::new(AtomicSlot::new());
        let drops = Arc::new(AtomicUsize::new(0));
        let original = Item {
            bit: 1,
            drops: drops.clone(),
            reenter: None,
        };
        assert!(slot.try_push(original).is_ok());
        let probe = Item {
            bit: 2,
            drops: drops.clone(),
            reenter: Some(slot.clone()),
        };
        let rejected = slot.try_push(probe).unwrap_err();
        let other = slot.clone();
        let claimant = thread::spawn(move || drop(other.try_pop()));
        drop(rejected);
        claimant.join().unwrap();
        drop(slot.try_pop());
        assert_eq!(drops.load(Ordering::Relaxed), 7);
        assert!(slot.try_pop().is_none());
    });
}
