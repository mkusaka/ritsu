//! Production BTreeMap mutations under Loom locks. Integer observer IDs
//! stand in for wakers. Only the owner removes its own registration.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
macro_rules! run {
    ($($i:item)*) => { $($i)* };
}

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

#[path = "../../src/primitives/version_steps.rs"]
mod version_steps;
use version_steps::{advance, observe};

#[test]
fn revision_or_close_between_check_and_registration_is_not_lost() {
    use loom::sync::atomic::{AtomicBool, Ordering};
    for close in [false, true] {
        loom::model(move || {
            let state = Arc::new(Mutex::new((0, false)));
            let map = Arc::new(Mutex::new((None, BTreeMap::new())));
            let mut seen = 0;
            assert_eq!(observe(0, false, &mut seen), None);
            let shared = state.clone();
            let queue = map.clone();
            // Model OnceLock visibility separately from the queue mutex.
            let initialized = Arc::new(AtomicBool::new(false));
            let registry = initialized.clone();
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
                if !registry.load(Ordering::Acquire) {
                    return None;
                }
                let mut guard = queue.lock().unwrap();
                let (h, t) = &mut *guard;
                let (mut first, mut rest) = detach_event(h, t);
                drop(guard);
                select_event(&mut first, &mut rest)
            });
            initialized.store(true, Ordering::Release);
            let mut next = 0;
            let mut ticket = {
                let mut guard = map.lock().unwrap();
                let (h, t) = &mut *guard;
                subscribe_event(h, t, &mut next, None)
            };
            let original = ticket;
            let mut result = {
                let guard = state.lock().unwrap();
                observe(guard.0, guard.1, &mut seen)
            };
            let pending = result.is_none() && {
                let mut guard = map.lock().unwrap();
                let (h, t) = &mut *guard;
                refresh_event(h, t, &mut ticket, Some(42)).is_ok()
            };
            let wake = publisher.join().unwrap();
            if result.is_none() {
                assert_eq!(wake, Some((original, pending.then_some(42))));
                let guard = state.lock().unwrap();
                result = observe(guard.0, guard.1, &mut seen);
            }
            assert_eq!(result, Some(if close { None } else { Some(1) }));
            let mut guard = map.lock().unwrap();
            let (h, t) = &mut *guard;
            let remaining = cancel_event(h, t, ticket);
            assert_ne!(wake.is_some(), remaining.is_some());
        });
    }
}

#[allow(dead_code)]
#[path = "../../src/primitives/grant_steps.rs"]
mod grant_steps;
use grant_steps::*;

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

#[path = "../../src/primitives/listener_steps.rs"]
mod listener_steps;
use listener_steps::{listening, poll_listener};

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

#[allow(dead_code)]
#[path = "../../src/primitives/inline_event_steps.rs"]
mod inline_event_steps;
use inline_event_steps::*;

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

include!("../../src/report_steps.rs");
report_steps!(run);
count_steps!(run);
partition_steps!(run);

#[test]
fn retirement_peer_cancellation_cannot_steal_terminal_notification() {
    loom::model(|| {
        let status = Arc::new(Mutex::new(outstanding(&[Some(())])));
        let mut head = None;
        let mut tail = BTreeMap::new();
        let mut next = 0;
        let peer = subscribe_event(&mut head, &mut tail, &mut next, Some(1));
        let queue = Arc::new(Mutex::new((head, tail)));
        let registry = queue.clone();
        let terminal = status.clone();
        let owner = thread::spawn(move || {
            *terminal.lock().unwrap() = outstanding(&[None::<()>]);
            let mut guard = registry.lock().unwrap();
            let (h, t) = &mut *guard;
            let (mut first, mut rest) = detach_event(h, t);
            drop(guard);
            let mut batch = BTreeMap::new();
            while let Some((id, w)) = select_event(&mut first, &mut rest) {
                assert!(batch.insert(id, w).is_none());
            }
            batch
        });
        let mut ticket = {
            let mut guard = queue.lock().unwrap();
            let (h, t) = &mut *guard;
            subscribe_event(h, t, &mut next, None)
        };
        let original = ticket;
        let wait = pending_report(*status.lock().unwrap(), ticket).is_some();
        let cancelled = {
            let mut guard = queue.lock().unwrap();
            let (h, t) = &mut *guard;
            cancel_event(h, t, peer)
        };
        let pending = wait && {
            let mut guard = queue.lock().unwrap();
            let (h, t) = &mut *guard;
            refresh_event(h, t, &mut ticket, Some(2)).is_ok()
        };
        let mut batch = owner.join().unwrap();
        assert!(matches!(
            (cancelled, batch.remove(&peer)),
            (Some(Some(1)), None) | (None, Some(Some(1)))
        ));
        let mut guard = queue.lock().unwrap();
        let (h, t) = &mut *guard;
        let selected = batch.remove(&original);
        if wait {
            assert_eq!(selected, Some(pending.then_some(2)));
            if pending {
                assert!(refresh_event(h, t, &mut ticket, Some(3)).is_err());
            }
            assert!(!listening(ticket));
        }
        let withdrawn = cancel_event(h, t, ticket);
        assert_ne!(selected.is_some(), withdrawn.is_some());
        assert!(batch.is_empty() && h.is_none() && t.is_empty());
        assert_eq!(partition(1, 1, *status.lock().unwrap(), 0), Some((0, 1, 0)));
    });
}

include!("../../src/io/edge_steps.rs");
edge_steps!(run);

#[test]
fn inline_readiness_detaches_overflow_before_dispatching_direct_observer() {
    loom::model(|| {
        let mut high = 0;
        let mut slot = None;
        let direct = enroll(&mut high, &mut slot).unwrap();
        assert_eq!(exchange(&mut slot, direct, 10), Ok(None));
        assert_eq!(enroll(&mut high, &mut slot), None);
        let mut head = None;
        let mut tail = BTreeMap::new();
        let mut next = 0;
        let peer = subscribe_event(&mut head, &mut tail, &mut next, 20);
        let survivor = subscribe_event(&mut head, &mut tail, &mut next, 30);
        let overflow = Arc::new(Mutex::new((head, tail)));
        let held = Arc::new(Mutex::new(slot));
        let secondary = overflow.clone();
        let primary = held.clone();
        let terminal = thread::spawn(move || {
            let last = detach_edge(&mut primary.lock().unwrap(), direct);
            let mut guard = secondary.lock().unwrap();
            let (h, t) = &mut *guard;
            let (mut a, mut b) = detach_event(h, t);
            drop(guard);
            let mut wakes = Vec::new();
            while let Some((_, w)) = select_event(&mut a, &mut b) {
                wakes.push(w);
            }
            wakes.push(last.unwrap());
            wakes
        });
        let removed = {
            let mut guard = overflow.lock().unwrap();
            let (h, t) = &mut *guard;
            cancel_event(h, t, peer)
        };
        let wakes = terminal.join().unwrap();
        assert_eq!(
            wakes,
            if removed.is_some() {
                vec![30, 10]
            } else {
                vec![20, 30, 10]
            }
        );
        let current = enroll(&mut high, &mut held.lock().unwrap()).unwrap();
        assert_eq!(exchange(&mut held.lock().unwrap(), current, 40), Ok(None));
        assert_eq!(detach_edge(&mut held.lock().unwrap(), direct), None);
        assert_eq!(detach_edge(&mut held.lock().unwrap(), high), Some(40));
        let mut guard = overflow.lock().unwrap();
        let (h, t) = &mut *guard;
        assert_eq!(cancel_event(h, t, survivor), None);
    });
}

#[test]
fn target_withdrawal_cannot_recall_detached_or_reused_entries() {
    for target_is_head in [false, true] {
        for registered in [false, true] {
            loom::model(move || {
                let mut head = None;
                let mut tail = BTreeMap::new();
                let mut next = 0;
                let target_value = registered.then_some(10);
                let (a, b) = if target_is_head {
                    (target_value, Some(20))
                } else {
                    (Some(20), target_value)
                };
                let first = subscribe_event(&mut head, &mut tail, &mut next, a);
                let second = subscribe_event(&mut head, &mut tail, &mut next, b);
                let target = if target_is_head { first } else { second };
                let queue = Arc::new(Mutex::new((head, tail)));
                let other = queue.clone();
                let broadcast = thread::spawn(move || {
                    let (mut selected, mut overflow) = {
                        let mut guard = other.lock().unwrap();
                        let (h, t) = &mut *guard;
                        let detached = detach_event(h, t);
                        assert_eq!(subscribe_event(h, t, &mut next, Some(30)), 2);
                        detached
                    };
                    let mut visited = Vec::new();
                    while let Some(pair) = select_event(&mut selected, &mut overflow) {
                        visited.push(pair);
                        thread::yield_now();
                    }
                    visited
                });
                let retired = {
                    let mut guard = queue.lock().unwrap();
                    let (h, t) = &mut *guard;
                    cancel_event(h, t, target)
                };
                let visited = broadcast.join().unwrap();
                // Outer Some means the target still owned its registration.
                // Inner None covers cancellation before the first poll.
                if let Some(value) = retired {
                    assert_eq!(value, target_value);
                    let peer = if target_is_head { second } else { first };
                    assert_eq!(visited, [(peer, Some(20))]);
                } else {
                    assert_eq!(visited, [(first, a), (second, b)]);
                }
                let mut guard = queue.lock().unwrap();
                let (h, t) = &mut *guard;
                assert_eq!(cancel_event(h, t, target), None);
                assert_eq!(select_event(h, t), Some((2, Some(30))));
                assert_eq!(select_event(h, t), None);
            });
        }
    }
}

#[path = "../../src/primitives/failure_steps.rs"]
mod failure_steps;
use failure_steps::retain_failure;

#[test]
fn withdrawal_and_failure_preserve_the_exact_dispatch_sequence() {
    for target in 0..4 {
        for observers in 0..16 {
            for faults in 0..16 {
                for before in [false, true] {
                    for guarded in [false, true] {
                        check_dispatch(target, observers, faults, before, guarded);
                    }
                }
            }
        }
    }
}

fn check_dispatch(target: u128, observers: u8, faults: u8, before: bool, guarded: bool) {
    let mut head = None;
    let mut tail = BTreeMap::new();
    let mut next = 0;
    let observer = |i: u128| (observers & (1 << i) != 0).then_some(i);
    let fails = |i: u128| faults & (1 << i) != 0;
    for i in 0..4 {
        let key = subscribe_event(&mut head, &mut tail, &mut next, observer(i));
        assert_eq!(key, i);
    }
    if before {
        let retired = cancel_event(&mut head, &mut tail, target);
        assert_eq!(retired, Some(observer(target)));
    }
    let (mut selected, mut overflow) = detach_event(&mut head, &mut tail);
    if !before {
        assert_eq!(cancel_event(&mut head, &mut tail, target), None);
    }
    let mut visited = Vec::new();
    let mut saved = None;
    let mut discarded = Vec::new();
    while let Some((key, value)) = select_event(&mut selected, &mut overflow) {
        if let Some(id) = value {
            assert_eq!(id, key);
            visited.push(id);
            if fails(id) {
                discarded.extend(retain_failure(&mut saved, id, guarded));
            }
        }
    }
    let expected: Vec<_> = (0..4)
        .filter(|&i| !before || i != target)
        .filter_map(observer)
        .collect();
    assert_eq!(visited, expected);
    let mut errors = expected.into_iter().filter(|&i| fails(i));
    let first = if guarded { None } else { errors.next() };
    assert_eq!(saved, first);
    assert!(discarded.into_iter().eq(errors));
}

#[path = "../../src/channel/retry_charge.rs"]
mod retry_charge;

#[test]
fn detach_before_refresh_is_the_only_immediate_retry() {
    loom::model(|| {
        let mut head = None;
        let mut tail = BTreeMap::new();
        let mut next = 0;
        let mut id = subscribe_event(&mut head, &mut tail, &mut next, None);
        let queue = Arc::new(Mutex::new((head, tail)));
        let peer = queue.clone();
        let detach = thread::spawn(move || {
            let mut guard = peer.lock().unwrap();
            let (h, t) = &mut *guard;
            let (selected, rest) = detach_event(h, t);
            assert!(rest.is_empty());
            selected.unwrap().1
        });
        let mut first = true;
        let mut charged = false;
        let mut latest = None;
        let mut poll = |observer| {
            let result = {
                let mut guard = queue.lock().unwrap();
                let (h, t) = &mut *guard;
                refresh_event(h, t, &mut id, Some(observer))
            };
            charged |= retry_charge::observe(&mut first, result.is_err());
            match result {
                Ok(old) => {
                    assert_eq!(old, latest.replace(observer));
                    false
                }
                Err(unused) => {
                    assert_eq!(unused, Some(observer));
                    true
                }
            }
        };
        let ready = poll(1) || poll(2);
        let selected = detach.join().unwrap();
        assert!(ready || poll(3));
        assert_eq!(selected, latest);
        assert_eq!(charged, selected.is_none());
        assert!(!listening(id));
    });
}
