//! Exercise the production deadline queue under racing registration,
//! cancellation and expiration. Clock ticks are controlled by the lock.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
include!("../../src/io/deadline_steps.rs");
macro_rules! items { ($($i:item)*) => { $($i)* }; }
deadline_steps!(items);

#[test]
fn delayed_refresh_cannot_reinsert_an_elapsed_key() {
    loom::model(|| {
        let mut queue = BTreeMap::new();
        queue.insert((1u64, 1u64), 10u8);
        queue.insert((1, 2), 20);
        let state = Arc::new(Mutex::new((0, queue)));
        let shared = state.clone();
        let refresher = thread::spawn(move || {
            let mut lock = shared.lock().unwrap();
            let expired = elapsed(1, lock.0);
            update_timer(&mut lock.1, (1, 1), 11, expired)
        });
        let first = {
            let mut lock = state.lock().unwrap();
            lock.0 = 1;
            check_clock(&mut lock.1, 1)
        };
        match refresher.join().unwrap() {
            (Some(10), None) => assert_eq!(first, (None, Some(11))),
            (None, Some(11)) => assert_eq!(first, (None, Some(10))),
            _ => panic!("duplicate refresh or missed expiration"),
        }
        let mut lock = state.lock().unwrap();
        assert_eq!(check_clock(&mut lock.1, 1), (None, Some(20)));
        assert!(lock.1.is_empty());
    })
}

#[test]
fn cancellation_or_expiration_owns_the_observer_once() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new(BTreeMap::from([((5u64, 1u64), 42u8)])));
        let next = shared.clone();
        let cancel = thread::spawn(move || remove_timer(&mut next.lock().unwrap(), (5, 1)));
        let (_, wake) = check_clock(&mut shared.lock().unwrap(), 5);
        assert!(matches!(
            (wake, cancel.join().unwrap()),
            (Some(42), None) | (None, Some(42))
        ));
        assert!(shared.lock().unwrap().is_empty());
    })
}

#[test]
fn cancelling_the_earliest_sleeper_does_not_hide_a_new_deadline() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new((
            BTreeMap::from([((10u64, 1u64), 1u8)]),
            Some(10),
        )));
        let next = shared.clone();
        let cancellation =
            thread::spawn(move || remove_timer(&mut next.lock().unwrap().0, (10, 1)));
        {
            let mut state = shared.lock().unwrap();
            update_timer(&mut state.0, (12, 2), 2, false);
            assert!(!advance_sleep(&mut state.1, 12));
            update_timer(&mut state.0, (7, 3), 3, false);
            assert!(advance_sleep(&mut state.1, 7));
        }
        assert_eq!(cancellation.join().unwrap(), Some(1));
        let mut state = shared.lock().unwrap();
        assert_eq!(state.1, Some(7));
        assert_eq!(check_clock(&mut state.0, 7), (None, Some(3)));
        assert_eq!(check_clock(&mut state.0, 7), (Some(12), None));
    });
}

include!("../../src/io/race_steps.rs");
race_steps!(items);
#[test]
fn ready_value_wins_while_driver_detaches_or_cancels() {
    loom::model(|| {
        let key = (4u64, 7u64);
        let mut pending = BTreeMap::new();
        pending.insert(key, 19u8);
        let queue = Arc::new(Mutex::new(pending));
        let shared = queue.clone();
        let detacher = thread::spawn(move || check_clock(&mut shared.lock().unwrap(), 4).1);
        let delivery = resolve(Some(9), true, ());
        let stopped = remove_timer(&mut queue.lock().unwrap(), key);
        let notified = detacher.join().unwrap();
        assert_eq!(delivery, Some(Ok(9)));
        assert!(matches!(
            (notified, stopped),
            (Some(19), None) | (None, Some(19))
        ));
        assert!(queue.lock().unwrap().is_empty());
    });
}

include!("../../src/io/clock_owner.rs");
clock_owner!(items);

#[test]
fn old_clock_cannot_take_a_successor_deadline() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new((Some(1u8), BTreeMap::new())));
        let registrar = shared.clone();
        let caller = thread::spawn(move || {
            let mut s = registrar.lock().unwrap();
            s.0.get_or_insert(2);
            update_timer(&mut s.1, (1u64, 1u64), 7u8, false);
        });
        let retired = {
            let mut s = shared.lock().unwrap();
            let empty = s.1.is_empty();
            detach_worker(&mut s.0, empty, false)
        };
        caller.join().unwrap();
        let mut s = shared.lock().unwrap();
        let old_active = drives_clock(s.0.map(|id| id == 1));
        assert_eq!(old_active, retired.is_none());
        let mut delivered = Vec::new();
        for id in [1, 2] {
            if drives_clock(s.0.map(|current| current == id)) {
                delivered.push((id, check_clock(&mut s.1, 1).1.unwrap()));
            }
        }
        assert_eq!(delivered, [(if old_active { 1 } else { 2 }, 7)]);
        assert!(s.1.is_empty());
    });
}
