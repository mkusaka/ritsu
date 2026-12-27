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
#[path = "../../src/primitives/subscription_steps.rs"]
mod subscription_steps;
#[path = "../../src/sync/init_steps.rs"]
mod init_steps;
#[allow(dead_code)]
#[path = "../../src/primitives/mutex_steps.rs"]
mod mutex_steps;
use init_steps::*;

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
                    *slot = start_work(|| {
                        runs.fetch_add(1, Ordering::Relaxed);
                        i
                    });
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

#[test]
fn cancelling_reacquisition_during_release_keeps_the_two_queues_independent() {
    use mutex_steps::{cancel_lock, claim_mutex, select_lock};

    loom::model(|| {
        let mut conditions = BTreeMap::new();
        let mut count = 0;
        let mut single = BTreeMap::new();
        let id = book(&mut conditions, &mut count, 10);
        let mut notification = Some(id);
        let selected = extract(&mut conditions);
        grant_single(&mut single, &selected);
        let other = book(&mut conditions, &mut count, 11);
        let notices = Arc::new(Mutex::new(conditions));

        let mut locks = BTreeMap::new();
        let mut next = 0;
        let mut reserved = Some(book(&mut locks, &mut next, 20));
        assert_eq!(reserved, notification);
        let peer = book(&mut locks, &mut next, 21);
        let shared = Arc::new(Mutex::new((None, false, locks)));
        let returning = shared.clone();
        let subscribers = notices.clone();
        let release = thread::spawn(move || {
            let wake = {
                let mut state = returning.lock().unwrap();
                let (value, busy, queue) = &mut *state;
                *value = Some(42);
                select_lock(queue, busy)
            };
            book(&mut subscribers.lock().unwrap(), &mut count, 12);
            wake
        });

        let (removed, handoff) = {
            let mut state = shared.lock().unwrap();
            let (_, busy, queue) = &mut *state;
            cancel_lock(queue, busy, &mut reserved)
        };
        let forwarded = {
            let mut q = notices.lock().unwrap();
            let (old, selected) = abandon(&mut q, &mut notification);
            assert!(old.is_none());
            assert!(redirect(
                selected,
                id,
                finish_single(&mut single, id, count)
            ));
            let chosen = extract(&mut q);
            grant_single(&mut single, &chosen);
            chosen
        };
        let wake = release.join().unwrap();
        assert_eq!(forwarded, Some((other, 11)));
        assert_eq!(extract(&mut notices.lock().unwrap()), Some((2, 12)));
        assert_eq!(handoff.or(wake), Some((peer, 21)));
        assert_eq!(removed.or(wake.map(|(_, w)| w)), Some(20));
        let mut state = shared.lock().unwrap();
        let (value, busy, queue) = &mut *state;
        let mut key = Some(peer);
        assert_eq!(claim_mutex(value, busy, queue, &mut key).0, Some(42));
        assert!(key.is_none() && !*busy && queue.is_empty());
    });
}

#[test]
fn completing_reacquisition_preserves_a_concurrent_notification() {
    use mutex_steps::{claim_mutex, select_lock};

    loom::model(|| {
        let mut q = BTreeMap::new();
        let mut next = 0;
        let id = book(&mut q, &mut next, 10);
        let mut single = BTreeMap::new();
        let notification = extract(&mut q);
        grant_single(&mut single, &notification);
        assert_eq!(notification, Some((id, 10)));
        let other = book(&mut q, &mut next, 11);
        let shared = Arc::new(Mutex::new((q, single)));
        let peer = shared.clone();
        let notify = thread::spawn(move || {
            let mut state = peer.lock().unwrap();
            let (q, single) = &mut *state;
            let chosen = extract(q);
            grant_single(single, &chosen);
            chosen
        });

        // The lock registry is independent, even when ticket numbers
        // agree. A successful claim consumes only its own condition right.
        let mut locks = BTreeMap::new();
        let mut counter = 0;
        let mut key = Some(book(&mut locks, &mut counter, 20));
        assert_eq!(key, Some(id));
        let mut slot = Some(42);
        let mut busy = false;
        assert_eq!(select_lock(&mut locks, &mut busy), Some((id, 20)));
        let (value, old) = claim_mutex(&mut slot, &mut busy, &locks, &mut key);
        assert_eq!((value, old), (Some(42), None));
        assert!(key.is_none() && !busy && slot.is_none());
        finish_single(&mut shared.lock().unwrap().1, id, 0);
        assert_eq!(notify.join().unwrap(), Some((other, 11)));
        let state = shared.lock().unwrap();
        assert!(state.0.is_empty());
        assert_eq!(state.1, BTreeMap::from([(other, ())]));
    });
}

#[test]
fn selection_racing_first_poll_or_refresh_keeps_cancellation_armed() {
    for prior in [None, Some(10)] {
        for one in [false, true] {
            loom::model(move || {
                let mut queue = BTreeMap::new();
                let mut next = 0;
                let id = book(&mut queue, &mut next, prior);
                let mut right = Some(id);
                let shared = Arc::new(Mutex::new((queue, next, BTreeMap::new(), 0)));
                let peer = shared.clone();
                let notify = thread::spawn(move || {
                    let mut state = peer.lock().unwrap();
                    let (queue, next, single, end) = &mut *state;
                    if one {
                        let picked = extract(queue);
                        grant_single(single, &picked);
                        picked.unwrap()
                    } else {
                        *end = *next;
                        let mut detached = detach(queue);
                        extract(&mut detached).unwrap()
                    }
                });

                let mut copy = right;
                let (ready, retired) = {
                    let mut state = shared.lock().unwrap();
                    let (queue, next, _, _) = &mut *state;
                    subscription_steps::poll_retry(queue, next, &mut copy, Some(11), true)
                };
                let delivered = notify.join().unwrap();
                if ready {
                    assert_eq!(copy, None);
                    assert_eq!(delivered, (id, prior));
                    assert_eq!(retired, Some(Some(11)));
                } else {
                    assert_eq!(copy, Some(id));
                    assert_eq!(delivered, (id, Some(11)));
                    assert_eq!(retired, Some(prior));
                }

                let mut state = shared.lock().unwrap();
                let (queue, next, single, end) = &mut *state;
                let later = book(queue, next, Some(12));
                let (old, selected) = abandon(queue, &mut right);
                assert_eq!((old, right), (None, None));
                let cutoff = finish_single(single, id, *end);
                let send = redirect(selected, id, cutoff);
                assert_eq!(send, one);
                let chosen = if send { extract(queue) } else { None };
                grant_single(single, &chosen);
                assert_eq!(chosen, one.then_some((later, Some(12))));
                assert_eq!(queue.contains_key(&later), !one);
                assert_eq!(single.contains_key(&later), one);
                assert!(!single.contains_key(&id));
            });
        }
    }
}
