//! Loom substitutes a locked slot for OnceLock and an exclusive turn
//! for the one-permit gate. Condition tests use the physical ticket bodies.
use loom::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
#[allow(dead_code)]
#[path = "../../src/primitives/grant_steps.rs"]
mod grant_steps;
use grant_steps::*;
include!("../../src/sync/init_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
init_steps!(run);

#[test]
fn contenders_recheck_publication_after_acquiring_the_turn() {
    loom::model(|| {
        let value = Arc::new(Mutex::new(None));
        let gate = Arc::new(Mutex::new(()));
        let runs = Arc::new(AtomicUsize::new(0));
        let workers = [1, 2].map(|i| {
            let value = value.clone();
            let gate = gate.clone();
            let runs = runs.clone();
            thread::spawn(move || {
                let observed = *value.lock().unwrap();
                if init_step(observed.is_some(), false) == Init::Read {
                    return observed.unwrap();
                }
                let _turn = gate.lock().unwrap();
                let mut slot = value.lock().unwrap();
                if init_step(slot.is_some(), true) == Init::Run {
                    runs.fetch_add(1, Ordering::Relaxed);
                    *slot = Some(i);
                }
                slot.unwrap()
            })
        });
        let [a, b] = workers.map(|h| h.join().unwrap());
        assert_eq!(a, b);
        assert_eq!(runs.load(Ordering::Relaxed), 1);
    });
}

#[test]
fn only_a_selected_single_survives_a_later_broadcast() {
    loom::model(|| {
        let mut q = BTreeMap::new();
        let mut next = 0;
        let id = book(&mut q, &mut next, 1);
        let mut ticket = Some(id);
        let mut single = BTreeMap::new();
        let selected = extract(&mut q);
        grant_single(&mut single, &selected);
        assert_eq!(selected, Some((id, 1)));
        let second = book(&mut q, &mut next, 2);
        let state = Arc::new(Mutex::new((q, 0)));
        let remote = state.clone();
        let broadcast = thread::spawn(move || {
            let mut state = remote.lock().unwrap();
            state.1 = next;
            let batch = detach(&mut state.0);
            book(&mut state.0, &mut next, 3);
            batch
        });
        let forwarded = {
            let mut state = state.lock().unwrap();
            let (_, selected) = abandon(&mut state.0, &mut ticket);
            let end = finish_single(&mut single, id, state.1);
            let wake = if redirect(selected, id, end) {
                extract(&mut state.0)
            } else {
                None
            };
            grant_single(&mut single, &wake);
            wake.unwrap()
        };
        let batch = broadcast.join().unwrap();
        let mut state = state.lock().unwrap();
        assert_eq!(single.len(), 1);
        assert!(single.contains_key(&forwarded.0));
        if batch.contains_key(&second) {
            assert_eq!(forwarded, (2, 3));
            let end = finish_single(&mut single, second, state.1);
            assert!(!redirect(true, second, end));
            assert!(state.0.is_empty());
        } else {
            assert_eq!(forwarded, (second, 2));
            assert_eq!(extract(&mut state.0), Some((2, 3)));
        }
        assert_eq!(finish_single(&mut single, forwarded.0, state.1), 0);
        assert!(single.is_empty());
    });
}

#[test]
fn publication_racing_first_subscription_never_leaves_a_stranded_token() {
    loom::model(|| {
        // Model the publication bit in OnceLock and a single lazy observer.
        let ready = Arc::new(AtomicUsize::new(0));
        let observer = Arc::new(Mutex::new(None));
        let publisher = {
            let ready = ready.clone();
            let observer = observer.clone();
            thread::spawn(move || {
                ready.store(1, Ordering::Release);
                publish_observers(&mut observer.lock().unwrap())
            })
        };
        let waited = if ready.load(Ordering::Acquire) == 0 {
            let mut flag = observer.lock().unwrap();
            if ready.load(Ordering::Acquire) == 0 {
                install_observer(&mut flag, 7);
            }
            *flag
        } else {
            None
        };
        assert_eq!(publisher.join().unwrap(), waited);
        assert!(observer.lock().unwrap().is_none());
    });
}
