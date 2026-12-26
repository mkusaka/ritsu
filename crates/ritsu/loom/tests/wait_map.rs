//! Production BTreeMap mutations under Loom locks. Integer observer IDs
//! stand in for wakers. Only the owner removes its own registration.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
include!("../../src/primitives/wait_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $($i)* };
}
wait_steps!(run);
ticket_map!(run);

#[test]
fn cancellation_and_selection_deliver_one_credit_to_the_survivor() {
    loom::model(|| {
        let mut map = BTreeMap::new();
        let mut next = 0;
        let first = book(&mut map, &mut next, 1);
        let second = book(&mut map, &mut next, 2);
        assert_eq!(refresh(&mut map, first, 3), Ok(1));
        let q = Arc::new(Mutex::new(map));
        let other = q.clone();
        let selecting = thread::spawn(move || extract(&mut other.lock().unwrap()).unwrap());
        let removed = withdraw(&mut q.lock().unwrap(), first);
        let forwarded = if forward(removed.is_some()) {
            extract(&mut q.lock().unwrap())
        } else {
            None
        };
        let selected = selecting.join().unwrap();
        assert_eq!(forwarded.unwrap_or(selected), (second, 2));
        if let Some(old) = removed {
            assert_eq!(old, 3);
            assert!(forwarded.is_none());
        } else {
            assert_eq!(selected, (first, 3));
        }
        assert!(q.lock().unwrap().is_empty());
    });
}

#[test]
fn broadcast_and_refresh_do_not_duplicate_or_destroy_a_waker() {
    loom::model(|| {
        let mut map = BTreeMap::new();
        let mut next = 0;
        let id = book(&mut map, &mut next, 1);
        let q = Arc::new(Mutex::new(map));
        let other = q.clone();
        let batch = thread::spawn(move || detach(&mut other.lock().unwrap()));
        let outcome = refresh(&mut q.lock().unwrap(), id, 2);
        let later = book(&mut q.lock().unwrap(), &mut next, 3);
        let mut batch = batch.join().unwrap();
        match outcome {
            Ok(1) => assert_eq!(withdraw(&mut batch, id), Some(2)),
            Err(2) => assert_eq!(withdraw(&mut batch, id), Some(1)),
            _ => panic!("invalid replacement"),
        }
        let mut live = q.lock().unwrap();
        assert_eq!(withdraw(&mut live, id), None);
        let sides = (withdraw(&mut batch, later), withdraw(&mut live, later));
        assert!(matches!(sides, (Some(3), None) | (None, Some(3))));
        if outcome.is_err() {
            assert_eq!(sides, (None, Some(3)));
        }
        assert!(batch.is_empty() && live.is_empty());
    });
}

include!("../../src/primitives/version_steps.rs");
version_steps!(run);

#[test]
fn revision_or_close_between_check_and_registration_is_not_lost() {
    for close in [false, true] {
        loom::model(move || {
            let state = Arc::new(Mutex::new((0, false)));
            let map = Arc::new(Mutex::new(BTreeMap::new()));
            let mut seen = 0;
            assert_eq!(observe(0, false, &mut seen), None);
            let shared = state.clone();
            let queue = map.clone();
            let publisher = thread::spawn(move || {
                let mut guard = shared.lock().unwrap();
                if close {
                    guard.1 = true;
                } else {
                    let (revision, sealed, accepted) = advance(guard.0, guard.1);
                    assert!(accepted);
                    *guard = (revision, sealed);
                }
                drop(guard);
                let mut batch = detach(&mut queue.lock().unwrap());
                extract(&mut batch)
            });
            let mut next = 0;
            let ticket = book(&mut map.lock().unwrap(), &mut next, 42);
            let mut result = {
                let guard = state.lock().unwrap();
                observe(guard.0, guard.1, &mut seen)
            };
            let wake = publisher.join().unwrap();
            if result.is_none() {
                assert_eq!(wake, Some((ticket, 42)));
                let guard = state.lock().unwrap();
                result = observe(guard.0, guard.1, &mut seen);
            }
            assert_eq!(result, Some(if close { None } else { Some(1) }));
            let remaining = withdraw(&mut map.lock().unwrap(), ticket);
            assert_ne!(wake.is_some(), remaining.is_some());
        });
    }
}

include!("../../src/primitives/grant_steps.rs");
grant_steps!(run);

#[test]
fn selected_grant_forwarding_preserves_rank_under_later_arrival() {
    loom::model(|| {
        let mut q = BTreeMap::new();
        let mut next = 0;
        let mut first = None;
        let mut target = None;
        subscribe(&mut q, &mut next, &mut first, 7usize);
        subscribe(&mut q, &mut next, &mut target, 8);
        let shared = Arc::new(Mutex::new(q));
        let release = shared.clone();
        let task = thread::spawn(move || extract(&mut release.lock().unwrap()).unwrap());
        let arrival = shared.clone();
        let contender = thread::spawn(move || {
            let mut ticket = None;
            subscribe(&mut arrival.lock().unwrap(), &mut next, &mut ticket, 9);
            ticket
        });
        let (withdrawn, forward) = abandon(&mut shared.lock().unwrap(), &mut first);
        let again = abandon(&mut shared.lock().unwrap(), &mut first);
        assert_eq!(again, (None, false));
        assert_eq!(withdrawn.is_none(), forward);
        let selected = task.join().unwrap();
        let later = contender.join().unwrap();
        let mut live = shared.lock().unwrap();
        let served = if forward {
            assert_eq!(selected.1, 7);
            extract(&mut live).unwrap()
        } else {
            selected
        };
        assert_eq!(served, (target.unwrap(), 8));
        assert_eq!(refresh(&mut live, target.unwrap(), 10), Err(10));
        assert_eq!(extract(&mut live), Some((later.unwrap(), 9)));
        assert!(live.is_empty());
    });
}

include!("../../src/primitives/listener_steps.rs");
listener_steps!(run);

#[test]
fn cancellation_and_batch_own_disjoint_observers() {
    loom::model(|| {
        let mut map = BTreeMap::new();
        let mut next = 0;
        let mut ticket = book(&mut map, &mut next, 10);
        let q = Arc::new(Mutex::new(map));
        let remote = q.clone();
        let broadcaster = thread::spawn(move || {
            let mut detached = detach(&mut remote.lock().unwrap());
            extract(&mut detached).map(|(_, value)| value)
        });
        let poll = poll_listener(&mut q.lock().unwrap(), &mut ticket, 11);
        let removed = if listening(ticket) {
            withdraw(&mut q.lock().unwrap(), ticket)
        } else {
            None
        };
        let woken = broadcaster.join().unwrap();
        match poll {
            Ok(10) => {
                assert_eq!(removed.or(woken), Some(11));
                assert_ne!(removed.is_some(), woken.is_some());
            }
            Err(11) => {
                assert!(!listening(ticket));
                assert_eq!(woken, Some(10));
                assert!(removed.is_none());
            }
            _ => panic!("observer identity changed"),
        }
        assert!(q.lock().unwrap().is_empty());
    });
}

include!("../../src/primitives/inline_event_steps.rs");
inline_event_steps!(run);

#[test]
fn cancelled_head_and_concurrent_selection_preserve_overflow_order() {
    loom::model(|| {
        let mut head = None;
        let mut tail = BTreeMap::new();
        let mut next = 0;
        let id = subscribe_event(&mut head, &mut tail, &mut next, 1);
        let second = subscribe_event(&mut head, &mut tail, &mut next, 2);
        let state = Arc::new(Mutex::new((head, tail)));
        let other = state.clone();
        let selecting = thread::spawn(move || {
            let mut lock = other.lock().unwrap();
            let (h, t) = &mut *lock;
            select_event(h, t)
        });
        let (removed, third) = {
            let mut lock = state.lock().unwrap();
            let (h, t) = &mut *lock;
            (cancel_event(h, t, id), subscribe_event(h, t, &mut next, 3))
        };
        let selection = selecting.join().unwrap();
        let mut lock = state.lock().unwrap();
        let (h, t) = &mut *lock;
        match removed {
            Some(1) => assert_eq!(selection, Some((second, 2))),
            None => {
                assert_eq!(selection, Some((id, 1)));
                assert_eq!(select_event(h, t), Some((second, 2)));
            }
            _ => panic!("withdrawn wrong observer"),
        }
        assert_eq!(select_event(h, t), Some((third, 3)));
        assert_eq!(select_event(h, t), None);
    });
}

#[test]
fn inline_refresh_racing_detach_preserves_the_new_registration() {
    loom::model(|| {
        let mut head = None;
        let mut tail = BTreeMap::new();
        let mut next = 0;
        let mut id = subscribe_event(&mut head, &mut tail, &mut next, 1);
        let state = Arc::new(Mutex::new((head, tail)));
        let other = state.clone();
        let batch = thread::spawn(move || {
            let mut lock = other.lock().unwrap();
            let (h, t) = &mut *lock;
            let batch = detach_event(h, t);
            subscribe_event(h, t, &mut next, 3);
            batch
        });
        let refreshed = {
            let mut lock = state.lock().unwrap();
            let (h, t) = &mut *lock;
            refresh_event(h, t, &mut id, 2)
        };
        let (first, rest) = batch.join().unwrap();
        assert!(rest.is_empty());
        match refreshed {
            Ok(1) => assert_eq!(first, Some((0, 2))),
            Err(2) => assert_eq!(first, Some((0, 1))),
            _ => panic!("invalid replacement"),
        }
        let mut lock = state.lock().unwrap();
        let (h, t) = &mut *lock;
        assert_eq!(cancel_event(h, t, id), None);
        assert_eq!(select_event(h, t), Some((1, 3)));
    });
}
