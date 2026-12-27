use loom::{
    sync::{Arc, Mutex},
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
#[allow(dead_code)]
#[path = "../../src/primitives/mutex_steps.rs"]
mod mutex_steps;
use mutex_steps::*;
#[allow(dead_code)]
#[path = "../../src/sync/lock_steps.rs"]
mod lock_steps;
use lock_steps::restore;
#[allow(dead_code)]
#[path = "../../src/sync/guard_steps.rs"]
mod guard_steps;
use guard_steps::restore_guard;

#[derive(Default)]
struct State {
    value: Option<usize>,
    reserved: bool,
    queue: BTreeMap<u128, usize>,
    next: u128,
}
impl State {
    fn poll(&mut self, key: &mut Option<u128>, observer: usize) -> (Option<usize>, Option<usize>) {
        poll_lock(
            &mut self.value,
            &mut self.reserved,
            &mut self.queue,
            &mut self.next,
            key,
            observer,
        )
    }
}

#[test]
fn cancellation_and_late_registration_cannot_steal_the_value() {
    loom::model(|| {
        let mut state = State::default();
        let mut a = None;
        let mut b = None;
        assert_eq!(state.poll(&mut a, 1), (None, None));
        assert_eq!(state.poll(&mut b, 2), (None, None));
        let shared = Arc::new(Mutex::new(state));
        let releasing = shared.clone();
        let release = thread::spawn(move || {
            let mut live = releasing.lock().unwrap();
            let State {
                value,
                queue,
                reserved,
                ..
            } = &mut *live;
            let mut borrowed = Some(42);
            let mut guard = lock_steps::withdraw(&mut borrowed);
            assert!(borrowed.is_none());
            restore_guard(value, &mut guard);
            assert!(guard.is_none());
            select_lock(queue, reserved)
        });
        let cancelling = shared.clone();
        let cancel = thread::spawn(move || {
            let mut live = cancelling.lock().unwrap();
            let State {
                queue, reserved, ..
            } = &mut *live;
            let (withdrawn, forwarded) = cancel_lock(queue, reserved, &mut a);
            assert!(a.is_none());
            assert_eq!(cancel_lock(queue, reserved, &mut a), (None, None));
            (withdrawn, forwarded)
        });
        let mut c = None;
        {
            let mut live = shared.lock().unwrap();
            let reserved = live.reserved;
            assert!(take_unreserved(&mut live.value, reserved).is_none());
            assert_eq!(live.poll(&mut c, 3), (None, None));
        }
        let selected = release.join().unwrap();
        let (withdrawn, forwarded) = cancel.join().unwrap();
        assert_eq!(forwarded.or(selected), Some((1, 2)));
        assert_eq!(withdrawn.or(selected.map(|(_, w)| w)), Some(1));
        let mut live = shared.lock().unwrap();
        assert_eq!(live.poll(&mut b, 4), (Some(42), Some(4)));
        assert_eq!(live.poll(&mut c, 5), (None, Some(3)));
        assert!(!live.reserved);
        assert!(live.value.is_none());
    });
}

#[test]
fn grant_before_probe_or_while_preparing_observer() {
    loom::model(|| {
        let mut state = State::default();
        let mut head = None;
        let mut next = None;
        assert_eq!(state.poll(&mut head, 1), (None, None));
        assert_eq!(state.poll(&mut next, 2), (None, None));
        let queue = Arc::new(Mutex::new(state));
        let other = queue.clone();
        let release = thread::spawn(move || {
            let mut state = other.lock().unwrap();
            let State {
                value,
                reserved,
                queue,
                ..
            } = &mut *state;
            restore_guard(value, &mut Some(9));
            select_lock(queue, reserved).unwrap()
        });
        let probe = |ticket: &mut Option<u128>| {
            let mut state = queue.lock().unwrap();
            let State {
                value,
                reserved,
                queue,
                ..
            } = &mut *state;
            let (result, prior) = claim_mutex(value, reserved, queue, ticket);
            if let Some(prior) = prior {
                assert_eq!(*prior, ticket.unwrap() as usize + 1);
            }
            result
        };
        // Non-selected successors cannot consume another ticket's grant.
        assert_eq!(probe(&mut next), None);
        assert_eq!(next, Some(1));
        let (result, old) = match probe(&mut head) {
            Some(v) => (Some(v), None),
            None => queue.lock().unwrap().poll(&mut head, 3),
        };
        let (id, observer) = release.join().unwrap();
        assert_eq!(id, 0);
        match old {
            None => assert_eq!((result, observer), (Some(9), 1)),
            Some(1) => {
                assert_eq!((result, observer), (None, 3));
                assert_eq!(probe(&mut head), Some(9));
            }
            Some(3) => assert_eq!((result, observer), (Some(9), 1)),
            _ => panic!("unexpected observer"),
        }
        assert!(head.is_none());
        let state = queue.lock().unwrap();
        assert!(!state.reserved && state.value.is_none());
        assert_eq!(state.queue, BTreeMap::from([(1, 2)]));
    });
}

#[test]
fn final_lock_reference_can_leave_on_either_side_of_cancellation() {
    use loom::sync::atomic::{AtomicUsize, Ordering};

    struct Owned {
        state: Mutex<State>,
        drops: Arc<AtomicUsize>,
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            let state = self.state.lock().unwrap();
            assert_eq!(state.value, Some(9));
            assert!(state.queue.is_empty() && !state.reserved);
            assert_eq!(self.drops.fetch_add(1, Ordering::Relaxed), 0);
        }
    }

    fn dispose(lock: Arc<Owned>, unwinding: bool) {
        let mut field = Some(lock);
        let guarded = guard_steps::take_on_panic(&mut field, unwinding);
        assert_eq!(guarded.is_some(), unwinding);
        assert_ne!(guarded.is_some(), field.is_some());
        drop(guarded);
    }

    loom::model(|| {
        let mut state = State::default();
        let mut key = None;
        assert_eq!(state.poll(&mut key, 7), (None, None));
        let drops = Arc::new(AtomicUsize::new(0));
        let held = Arc::new(Owned {
            state: Mutex::new(state),
            drops: drops.clone(),
        });
        let call = held.clone();
        let cancel = thread::spawn(move || {
            let mut state = call.state.lock().unwrap();
            let State {
                queue, reserved, ..
            } = &mut *state;
            let (old, forward) = cancel_lock(queue, reserved, &mut key);
            assert!(forward.is_none() && key.is_none());
            drop(state);
            // Retirement can fail only if it owns the queued observer.
            dispose(call, old.is_some());
            old
        });

        let selected = {
            let mut state = held.state.lock().unwrap();
            let State {
                value,
                queue,
                reserved,
                ..
            } = &mut *state;
            restore_guard(value, &mut Some(9));
            select_lock(queue, reserved)
        };
        // The complementary case is failure while delivering the grant.
        dispose(held, selected.is_some());
        let retired = cancel.join().unwrap();
        assert_eq!(selected.is_some(), retired.is_none());
        assert_eq!(selected.map(|(_, id)| id).or(retired), Some(7));
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    });
}
