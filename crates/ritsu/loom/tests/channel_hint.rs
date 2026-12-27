//! The observer may be arbitrarily stale. Locked state always decides
//! between retrying an operation and registering for a future wake.
use loom::{
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Arc, Mutex,
    },
    thread,
};
use std::collections::BTreeMap;
#[path = "../../src/hint_steps.rs"]
mod hint_steps;
mod hint {
    pub use loom::hint::spin_loop;
    // The miss counter below already cuts the loop to one sample.
    pub fn spins(wanted: u16) -> u16 {
        wanted
    }
}
include!("../../src/channel_hint.rs");
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
#[allow(dead_code)]
#[path = "../../src/primitives/grant_steps.rs"]
mod grant_steps;
use grant_steps::*;
#[path = "../../src/primitives/subscription_steps.rs"]
mod subscription_steps;
use subscription_steps::poll_retry;

#[test]
fn stale_hint_cannot_replace_the_locked_recheck() {
    for sending in [false, true] {
        for stale in [false, true] {
            loom::model(move || {
                let state = Arc::new(Mutex::new((sending, BTreeMap::new())));
                let hint = Arc::new(Hint::default());
                // Exercise the production backoff path with one sample.
                hint.misses.store(32, Ordering::Relaxed);
                hint.publish(1, usize::from(stale));
                let peer = state.clone();
                let remote = hint.clone();
                let worker = thread::spawn(move || {
                    let mut guard = peer.lock().unwrap();
                    guard.0 = !sending;
                    remote.publish(1, usize::from(guard.0));
                    extract(&mut guard.1)
                });
                let mut ticket = None;
                let mut next = 0;
                hint.probe(sending);
                let ready = {
                    let mut guard = state.lock().unwrap();
                    let ready = guard.0 != sending;
                    poll_retry(&mut guard.1, &mut next, &mut ticket, 42, ready)
                };
                let wake = worker.join().unwrap();
                if ready.0 {
                    assert_eq!(ready.1, Some(42));
                    assert_eq!(ticket, None);
                    assert_eq!(wake, None);
                } else {
                    assert_eq!(ticket, Some(0));
                    assert_eq!(wake, Some((0, 42)));
                }
                assert!(state.lock().unwrap().1.is_empty());
            });
        }
    }
}

#[test]
fn full_probe_then_backoff_and_recovery() {
    loom::model(|| {
        let hint = Hint::default();
        hint.misses.store(31, Ordering::Relaxed);
        hint.probe(false);
        assert_eq!(hint.misses.load(Ordering::Relaxed), 32);
        hint.publish(1, 1);
        hint.probe(false);
        assert_eq!(hint.misses.load(Ordering::Relaxed), 0);
    });
}

#[test]
fn publishing_a_larger_channel_never_updates_the_probe() {
    loom::model(|| {
        let hint = Hint::default();
        hint.publish(2, 2);
        assert!(!hint.occupied.load(Ordering::Relaxed));
        hint.publish(1, 1);
        hint.publish(usize::MAX, 0);
        assert!(hint.occupied.load(Ordering::Relaxed));
        hint.publish(1, 0);
        assert!(!hint.occupied.load(Ordering::Relaxed));
    });
}
