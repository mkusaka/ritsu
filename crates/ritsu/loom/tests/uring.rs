//! Exercise the production CAS loop with Loom atomics.
use loom::sync::{atomic, Arc};
use loom::thread;

#[path = "../../src/uring_state.rs"]
mod state;
use state::Gate;

#[test]
fn cancellation_and_dispatch_have_exactly_one_winner() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        assert!(!gate.finish());
        let dropper = gate.clone();
        let cancel = thread::spawn(move || dropper.cancel());
        let started = gate.start();
        assert!(gate.finish());
        assert_ne!(started, cancel.join().unwrap());
        assert!(!gate.start());
        assert!(!gate.cancel());
        assert!(!gate.finish());
    });
}

#[test]
fn repeated_cancellation_does_not_reclaim_a_running_buffer() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let observer = gate.clone();
        let canceller = thread::spawn(move || {
            let first = observer.cancel();
            assert!(!observer.cancel());
            first
        });
        let started = gate.start();
        assert_ne!(started, canceller.join().unwrap());
        assert!(gate.finish());
        assert!(!gate.finish());
    });
}

#[test]
fn loss_seals_the_gate_before_or_after_cancel() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let observer = gate.clone();
        let canceller = thread::spawn(move || observer.cancel());
        assert!(gate.lose());
        canceller.join().unwrap();
        assert!(!gate.cancel());
        assert!(!gate.start());
        assert!(!gate.finish());
        assert!(!gate.lose());
    });
}

#[test]
fn running_can_finish_or_be_lost_but_never_both() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        assert!(gate.start());
        let observer = gate.clone();
        let loss = thread::spawn(move || observer.lose());
        let finished = gate.finish();
        assert_ne!(finished, loss.join().unwrap());
        assert!(!gate.cancel());
        assert!(!gate.start());
    });
}

include!("../../src/ring_steps.rs");
macro_rules! items { ($($i:item)*) => { $($i)* }; }
ring_steps!(items);
#[test]
fn completion_exclusively_reclaims_started_buffer() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        assert!(gate.start());
        let observer = gate.clone();
        let cancel = thread::spawn(move || observer.cancel());
        let mut flight = Some(Box::new(17u8));
        assert!(claim_completion(&mut flight, 1, 2).is_none());
        let owned = claim_completion(&mut flight, 1, 1).unwrap();
        assert!(gate.finish());
        assert!(!cancel.join().unwrap());
        assert!(claim_completion(&mut flight, 1, 1).is_none());
        assert_eq!(*owned, 17);
    });
}

recovery_steps!(items);
#[test]
fn frozen_submission_boundary_racing_loss_and_final_cqe() {
    for pending in 0..=3 {
        loom::model(move || {
            let k = consumed_prefix(2, pending);
            let gate = Arc::new(Gate::new());
            assert!(gate.start());
            let peer = gate.clone();
            let loss = thread::spawn(move || peer.lose());
            let mut slot = Some(Box::new(5));
            let early = withdraw(&mut slot, 1, k);
            assert_eq!(early.is_some(), pending == 1 || pending == 2);
            let finished = gate.finish();
            let late = claim_completion(&mut slot, 1, 1);
            assert_ne!(early.is_some(), late.is_some());
            assert_ne!(loss.join().unwrap(), finished);
            assert_eq!(*early.or(late).unwrap(), 5);
        });
    }
}
