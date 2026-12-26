#![cfg(target_has_atomic = "64")]
#![forbid(unsafe_code)]
use loom::{sync, thread};
use sync::atomic::{AtomicU8, Ordering};
include!("../../../ritsu/src/ticket_gate.rs");
mod tickets {
    include!("../../src/tickets.rs");
}

#[test]
fn quarantine_matches_exactly_one_outstanding_wake() {
    loom::model(|| {
        let gate = sync::Arc::new(Gate::new());
        let (tx, mut rx) = tickets::channel();
        // Model a poll on slot zero alongside six queued peers.
        for id in 1..tickets::CAPACITY {
            tx.try_send(id as u8).unwrap()
        }
        let mut wakes = Vec::new();
        for _ in 0..2 {
            let gate = gate.clone();
            let tx = tx.clone();
            wakes.push(thread::spawn(move || {
                if gate.claim() {
                    tx.try_send(0).unwrap()
                }
            }));
        }
        let quarantine = gate.retire();
        for wake in wakes {
            wake.join().unwrap()
        }
        assert!(!gate.claim());
        for id in 1..tickets::CAPACITY {
            assert_eq!(rx.try_recv(), Ok(id as u8))
        }
        if quarantine {
            assert_eq!(rx.try_recv(), Ok(0))
        }
        assert_eq!(rx.try_recv(), Err(tickets::RecvError::Empty));
    });
}

#[test]
fn wake_either_requeues_or_publishes_to_current_poll() {
    loom::model(|| {
        let gate = sync::Arc::new(Gate::new());
        assert!(gate.claim());
        let payload = sync::Arc::new(AtomicU8::new(0));
        let (remote, data) = (gate.clone(), payload.clone());
        let wake = thread::spawn(move || {
            data.store(42, Ordering::Relaxed);
            remote.claim()
        });
        gate.begin();
        let observed = payload.load(Ordering::Relaxed);
        if !wake.join().unwrap() {
            assert_eq!(observed, 42)
        }
    });
}
