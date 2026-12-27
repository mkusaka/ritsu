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

include!("../../../ritsu/src/ticket_route.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
ticket_route!(rust_items);

#[test]
fn paused_claim_does_not_block_another_shard_with_the_same_local_byte() {
    loom::model(|| {
        let (a, mut rx_a) = tickets::channel();
        let (b, mut rx_b) = tickets::channel();
        let gate = Gate::new();
        assert!(gate.claim());
        let (first, x) = locate(0);
        let (second, y) = locate(7);
        assert_eq!(x, y);
        let producer = thread::spawn(move || b.try_send(y).unwrap());
        producer.join().unwrap();
        assert_eq!(rx_a.try_recv(), Err(tickets::RecvError::Empty));
        assert_eq!(advance(first, 2), second);
        assert_eq!(restore(second, rx_b.try_recv().unwrap()), 7);
        assert!(gate.retire());
        a.try_send(x).unwrap();
        assert_eq!(advance(second, 2), first);
        assert_eq!(restore(first, rx_a.try_recv().unwrap()), 0);
        assert!(!gate.claim());
    });
}

#[test]
fn a_retired_gate_keeps_an_already_published_ticket_visible() {
    loom::model(|| {
        let gate = Gate::new();
        let lane = tickets::Word::new();
        assert!(lane.is_empty());
        assert!(gate.claim());
        lane.try_send(0).unwrap();
        assert!(gate.retire());
        assert!(!lane.is_empty());
        assert_eq!(lane.try_recv(), Ok(0));
        assert!(lane.is_empty());
    });
}
