//! The private abort flag and a preexisting ticket share a gate.
#![allow(dead_code)]
use loom::{
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc,
    },
    thread,
};
include!("../../src/ticket_gate.rs");
include!("../../src/ticket_abort.rs");
abort_steps!(gate_items);

#[test]
fn merged_abort_suppresses_poll_or_obtains_a_new_ticket() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let flag = Arc::new(AtomicBool::new(false));
        assert!(gate.claim());
        let sender = gate.clone();
        let requested = flag.clone();
        let abort = thread::spawn(move || {
            request_abort(&requested);
            sender.claim()
        });
        gate.begin();
        let polled = can_poll(&flag);
        let next = abort.join().unwrap();
        assert!(!polled || next);
        assert_eq!(gate.retire(), next);
        request_abort(&flag);
        assert!(!gate.claim());
    });
}

#[test]
fn two_aborters_cannot_make_a_queued_task_runnable_again() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let flag = Arc::new(AtomicBool::new(false));
        let mut peers = Vec::new();
        for _ in 0..2 {
            let sender = gate.clone();
            let requested = flag.clone();
            peers.push(thread::spawn(move || {
                request_abort(&requested);
                sender.claim()
            }));
        }
        // Observe the gate without acquiring either writer's view.
        let selected = gate.0.load(Ordering::Relaxed) == QUEUED;
        if selected {
            gate.begin();
            assert!(!can_poll(&flag));
        }
        let delivered = peers
            .into_iter()
            .filter_map(|p| p.join().unwrap().then_some(()))
            .count();
        assert_eq!(
            delivered,
            usize::from(selected) + usize::from(gate.retire())
        );
        assert!(!gate.claim());
    });
}
