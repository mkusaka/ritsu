#![cfg(target_has_atomic = "64")]
#![forbid(unsafe_code)]
use loom::{sync, thread};
mod tickets {
    include!("../../src/tickets.rs");

    // Pause after the production loop loads its snapshot, before CAS. Other
    // threads must make progress even if the snapshot later reappears.
    pub fn paused(
        tx: &Sender,
        value: u8,
        loaded: super::sync::mpsc::Sender<()>,
        resume: super::sync::mpsc::Receiver<()>,
    ) {
        let once = std::cell::Cell::new(false);
        let before = tx.0.apply(|word| {
            if !once.replace(true) {
                loaded.send(()).unwrap();
                resume.recv().unwrap();
            }
            send_byte(word, value)
        });
        assert!(before[7] < 7);
    }
}
use tickets::{channel, RecvError, SendError, CAPACITY};

#[test]
fn paused_producer_does_not_reserve_a_hole() {
    loom::model(|| {
        let (tx, mut rx) = channel();
        let (loaded, wait) = sync::mpsc::channel();
        let (resume, go) = sync::mpsc::channel();
        let other = tx.clone();
        let producer = thread::spawn(move || tickets::paused(&other, 99, loaded, go));
        wait.recv().unwrap();
        for i in 0..CAPACITY {
            tx.try_send(i as u8).unwrap();
        }
        assert_eq!(tx.try_send(77), Err(SendError::Full(77)));
        for i in 0..CAPACITY {
            assert_eq!(rx.try_recv(), Ok(i as u8));
        }
        resume.send(()).unwrap();
        producer.join().unwrap();
        assert_eq!(rx.try_recv(), Ok(99));
        assert_eq!(rx.try_recv(), Err(RecvError::Empty));
    });
}

#[test]
fn close_races_producers_and_preserves_accepted_set() {
    loom::model(|| {
        let (tx, mut rx) = channel();
        let other = tx.clone();
        let a = thread::spawn(move || other.try_send(3));
        let second = tx.clone();
        let b = thread::spawn(move || second.try_send(5));
        assert!(tx.close());
        let mut expected = Vec::new();
        for (id, out) in [(3, a.join().unwrap()), (5, b.join().unwrap())] {
            match out {
                Ok(()) => expected.push(id),
                Err(e) => assert_eq!(e, SendError::Closed(id)),
            }
        }
        let mut found = Vec::new();
        while let Ok(x) = rx.try_recv() {
            found.push(x);
        }
        assert_eq!(rx.try_recv(), Err(RecvError::Closed));
        found.sort_unstable();
        assert_eq!(found, expected);
    });
}

#[test]
fn receive_observes_prior_payload_publication() {
    use sync::atomic::{AtomicUsize, Ordering};
    loom::model(|| {
        let (tx, mut rx) = channel();
        let value = sync::Arc::new(AtomicUsize::new(0));
        let data = value.clone();
        let reader =
            thread::spawn(move || (rx.try_recv() == Ok(3)).then(|| data.load(Ordering::Relaxed)));
        value.store(42, Ordering::Relaxed);
        let _ = tx.try_send(3);
        if let Some(seen) = reader.join().unwrap() {
            assert_eq!(seen, 42, "stale publication");
        }
    });
}

// Same queue with acquire removed from loads and CAS.
// The independent payload store no longer happens-before the observing load.
mod weakened {
    mod sync {
        pub use loom::sync::Arc;
        pub mod atomic {
            pub use loom::sync::atomic::Ordering;
            pub struct AtomicU64(loom::sync::atomic::AtomicU64);
            impl AtomicU64 {
                pub fn new(value: u64) -> Self {
                    Self(loom::sync::atomic::AtomicU64::new(value))
                }
                pub fn load(&self, order: Ordering) -> u64 {
                    assert_eq!(order, Ordering::Acquire);
                    self.0.load(Ordering::Relaxed)
                }
                pub fn compare_exchange(
                    &self,
                    before: u64,
                    next: u64,
                    success: Ordering,
                    failure: Ordering,
                ) -> Result<u64, u64> {
                    assert_eq!(success, Ordering::AcqRel);
                    assert_eq!(failure, Ordering::Acquire);
                    self.0
                        .compare_exchange(before, next, Ordering::Release, Ordering::Relaxed)
                }
            }
        }
    }
    pub mod tickets {
        include!("../../src/tickets.rs");
    }
}

#[test]
#[should_panic(expected = "stale publication")]
fn weakened_acquire_can_lose_publication() {
    use sync::atomic::{AtomicUsize, Ordering};
    loom::model(|| {
        assert_eq!(weakened::tickets::CAPACITY, 7);
        let (tx, mut rx) = weakened::tickets::channel();
        let value = sync::Arc::new(AtomicUsize::new(0));
        let data = value.clone();
        let reader =
            thread::spawn(move || (rx.try_recv() == Ok(3)).then(|| data.load(Ordering::Relaxed)));
        value.store(42, Ordering::Relaxed);
        let _ = tx.try_send(3);
        if let Some(seen) = reader.join().unwrap() {
            assert_eq!(seen, 42, "stale publication");
        }
    });
}

#[test]
fn inline_consumers_race_at_close() {
    loom::model(|| {
        let lane = sync::Arc::new(tickets::Word::new());
        lane.try_send(255).unwrap();
        assert!(!lane.is_empty());
        let other = lane.clone();
        let peer = thread::spawn(move || other.try_recv());
        assert!(lane.close());
        let owner = lane.try_recv();
        let remote = peer.join().unwrap();
        assert!(matches!(
            (owner, remote),
            (Ok(255), Err(RecvError::Empty | RecvError::Closed))
                | (Err(RecvError::Closed), Ok(255))
        ));
        assert!(lane.is_empty());
        assert_eq!(lane.try_recv(), Err(RecvError::Closed));
        assert_eq!(lane.try_send(0), Err(SendError::Closed(0)));
    });
}

#[test]
#[should_panic(expected = "stale occupancy")]
fn weakened_occupancy_can_lose_publication() {
    use sync::atomic::{AtomicUsize, Ordering};
    loom::model(|| {
        let lane = sync::Arc::new(weakened::tickets::Word::new());
        let data = sync::Arc::new(AtomicUsize::new(0));
        let peer = lane.clone();
        let payload = data.clone();
        let reader =
            thread::spawn(move || (!peer.is_empty()).then(|| payload.load(Ordering::Relaxed)));
        data.store(42, Ordering::Relaxed);
        lane.try_send(0).unwrap();
        if let Some(seen) = reader.join().unwrap() {
            assert_eq!(seen, 42, "stale occupancy");
        }
    });
}

#[test]
fn occupied_lane_acquires_publication() {
    use sync::atomic::{AtomicUsize, Ordering};
    loom::model(|| {
        let lane = sync::Arc::new(tickets::Word::new());
        let data = sync::Arc::new(AtomicUsize::new(0));
        let peer = lane.clone();
        let payload = data.clone();
        let reader =
            thread::spawn(move || (!peer.is_empty()).then(|| payload.load(Ordering::Relaxed)));
        data.store(42, Ordering::Relaxed);
        lane.try_send(0).unwrap();
        if let Some(seen) = reader.join().unwrap() {
            assert_eq!(seen, 42, "stale occupancy");
        }
    });
}
