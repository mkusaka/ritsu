//! Run the production reservation, retry and destructor with Loom RMWs.
//! Only the account fields are needed; no driver, base teardown or notifier.
#![allow(dead_code)]
use loom::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    thread,
};
use std::sync::Arc;

#[path = "../../ritsu-http/src/h2/charges.rs"]
mod charges;
#[path = "../../ritsu-http/src/h2/ledger.rs"]
mod ledger;
#[path = "../../ritsu-http/src/h2/settlement.rs"]
mod settlement;

struct Budget {
    server: (AtomicUsize, usize),
    used: AtomicUsize,
    output: AtomicUsize,
    starved: AtomicBool,
}

fn budget(limit: usize) -> Arc<Budget> {
    Arc::new(Budget {
        server: (AtomicUsize::new(0), limit),
        used: AtomicUsize::new(0),
        output: AtomicUsize::new(0),
        starved: AtomicBool::new(false),
    })
}

fn balance(b: &Budget, bytes: usize) {
    assert_eq!(b.server.0.load(Relaxed), bytes);
    assert_eq!(b.used.load(Relaxed), bytes);
    assert_eq!(b.output.load(Relaxed), bytes);
}

fn explore(f: impl Fn() + Send + Sync + 'static) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(2);
    model.check(f);
}

#[test]
fn exactly_one_owner_at_the_limit() {
    explore(|| {
        let b = budget(1);
        let peer = b.clone();
        let worker = thread::spawn(move || peer.reserve(1, true));
        let local = b.reserve(1, true);
        let remote = worker.join().unwrap();
        assert_ne!(local.is_some(), remote.is_some());
        balance(&b, 1);
        drop((local, remote));
        balance(&b, 0);
    });
}

#[test]
fn reserve_during_shrink_and_unwind() {
    explore(|| {
        let b = budget(2);
        let mut held = b.reserve(2, true).unwrap();
        let peer = b.clone();
        let worker = thread::spawn(move || peer.reserve(2, true));
        held.shrink(1);
        // Even a successful reduction by one cannot admit two more.
        assert!(b.server.0.load(Relaxed) <= 2);
        // Unwind the holder without running a panic hook on every schedule.
        let unwind = std::panic::catch_unwind(move || {
            let _held = held;
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(unwind.is_err());
        let other = worker.join().unwrap();
        balance(&b, if other.is_some() { 2 } else { 0 });
        drop(other);
        balance(&b, 0);
    });
}

#[test]
fn cancel_retry_during_output_release() {
    explore(|| {
        let b = budget(2 * ledger::MIB);
        let full = b.queue(ledger::MIB).unwrap().unwrap();
        assert!(b.queue(1).unwrap().is_none());
        assert!(b.starved.load(Relaxed));
        balance(&b, ledger::MIB);
        let peer = b.clone();
        let waiter = thread::spawn(move || {
            // Cancel immediately, whether still waiting or already granted.
            let grant = peer.queue(1).unwrap();
            assert!(peer.output.load(Relaxed) <= ledger::MIB);
            drop(grant);
        });
        drop(full);
        waiter.join().unwrap();
        balance(&b, 0);
        let next = b.queue(ledger::MIB).unwrap().unwrap();
        balance(&b, ledger::MIB);
        drop(next);
        balance(&b, 0);
    });
}
