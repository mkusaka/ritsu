//! Real queue, waiter and ownership bodies under Loom locks. Driver polling,
//! OS callbacks and the async wrappers are outside this bounded check.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
#[allow(dead_code)]
#[path = "../../src/channel_steps.rs"]
mod channel_steps;
use channel_steps::{commit, consume, seal, TryRecvError, TrySendError};
#[path = "../../src/sync/lock_steps.rs"]
mod lock_steps;
use lock_steps::{restore, withdraw};
#[path = "../../../verus-async/src/waiter.rs"]
mod waiter;
use waiter::{claim, register};
#[path = "../../src/permit_steps.rs"]
mod permit_steps;
use permit_steps::release_credit;
#[path = "../../src/channel/oneshot_steps.rs"]
mod oneshot;
#[path = "../../../verus-memory/src/transitions.rs"]
mod transitions;
use transitions::{close, publish, take, Slot, TryTakeError};

// One send against one poll, then a retry on notification. A detached
// observer stands for a wake owed outside the lock, not actual delivery.
fn send_or_register(lose_wake: bool) {
    loom::model(move || {
        let state = Arc::new(Mutex::new((Slot::Empty, None)));
        let sender = state.clone();
        let send = thread::spawn(move || {
            let (slot, waiting) = &mut *sender.lock().unwrap();
            let (result, wake) = oneshot::complete(slot, waiting, 7);
            result.unwrap();
            wake.is_some() && !lose_wake
        });
        let poll = || {
            let (slot, waiting) = &mut *state.lock().unwrap();
            oneshot::poll_once(slot, waiting, ()).0
        };
        let first = poll();
        let notified = send.join().unwrap();
        if first == Err(TryTakeError::Empty) {
            assert!(notified, "lost registered observer");
            assert_eq!(poll(), Ok(7));
        } else {
            assert_eq!(first, Ok(7));
            assert!(!notified);
        }
        let (slot, waiting) = &mut *state.lock().unwrap();
        assert!(matches!(
            oneshot::retire(slot, waiting),
            (Slot::Closed, None)
        ));
    });
}

#[test]
fn oneshot_value_or_wake() {
    send_or_register(false);
}

#[test]
#[should_panic(expected = "lost registered observer")]
fn oneshot_omitted_wake() {
    send_or_register(true);
}

#[test]
fn close_and_two_senders_keep_every_value() {
    loom::model(|| {
        let q = Arc::new(Mutex::new((VecDeque::new(), false)));
        let mut workers = vec![];
        for value in 0..2 {
            let queue = q.clone();
            workers.push(thread::spawn(move || {
                let mut state = queue.lock().unwrap();
                let closed = state.1;
                commit(&mut state.0, closed, 1, value)
            }));
        }
        let mut owned = vec![];
        {
            let mut state = q.lock().unwrap();
            assert!(seal(&mut state.1));
            if let Ok(value) = consume(&mut state.0, true) {
                owned.push(value)
            }
            assert_eq!(consume(&mut state.0, true), Err(TryRecvError::Closed));
        }
        for worker in workers {
            if let Err(TrySendError::Full(value) | TrySendError::Closed(value)) =
                worker.join().unwrap()
            {
                owned.push(value)
            }
        }
        owned.sort_unstable();
        assert_eq!(owned, [0, 1]);
    });
}

#[test]
fn registration_before_recheck_observes_or_receives_publication() {
    loom::model(|| {
        let ready = Arc::new(Mutex::new(false));
        let waiter = Arc::new(Mutex::new(None));
        let sender = {
            let waiter = waiter.clone();
            let ready = ready.clone();
            thread::spawn(move || {
                *ready.lock().unwrap() = true;
                let token = claim(&mut *waiter.lock().unwrap());
                token
            })
        };
        assert_eq!(register(&mut *waiter.lock().unwrap(), 1), None);
        let seen = *ready.lock().unwrap();
        let claimed = sender.join().unwrap();
        assert!(seen || claimed == Some(1));
    });
}

#[test]
fn exclusive_take_and_restore_preserve_single_value() {
    loom::model(|| {
        let cell = Arc::new(Mutex::new(Some(0)));
        let worker = {
            let cell = cell.clone();
            thread::spawn(move || {
                let value = withdraw(&mut *cell.lock().unwrap());
                if let Some(v) = value {
                    let mut lock = cell.lock().unwrap();
                    assert!(lock.is_none());
                    restore(&mut *lock, v + 1);
                    true
                } else {
                    false
                }
            })
        };
        let value = withdraw(&mut *cell.lock().unwrap());
        if let Some(v) = value {
            let mut lock = cell.lock().unwrap();
            assert!(lock.is_none());
            restore(&mut *lock, v + 1);
        }
        let completed = worker.join().unwrap() as usize + value.is_some() as usize;
        assert_eq!(*cell.lock().unwrap(), Some(completed));
        assert_eq!(Arc::strong_count(&cell), 1);
    });
}

#[test]
fn cancellation_racing_selection_restores_one_credit() {
    loom::model(|| {
        // (free, waiting). When no longer waiting the selected acquisition
        // either owns the grant or has already been cancelled.
        let state = Arc::new(Mutex::new((0, true)));
        let release = {
            let state = state.clone();
            thread::spawn(move || {
                let mut s = state.lock().unwrap();
                let (free, transfer) = release_credit(s.0, s.1);
                s.0 = free;
                if transfer {
                    s.1 = false;
                }
            })
        };
        {
            let mut s = state.lock().unwrap();
            if s.1 {
                s.1 = false;
            } else {
                s.0 = release_credit(s.0, false).0;
            }
        }
        release.join().unwrap();
        assert_eq!(*state.lock().unwrap(), (1, false));
    });
}

#[path = "../../src/writer_steps.rs"]
mod writer_steps;
use writer_steps::{pass_writer, start_writer};
#[test]
fn second_pop_or_writer_commit_preserves_retry() {
    loom::model(|| {
        // Queue starts full with two sleeping writers. The first pop
        // selects one. A second removal races the selected commit.
        assert!(start_writer(2, 2));
        let pair = Arc::new(Mutex::new((1usize, 0usize)));
        let p = pair.clone();
        let sender = thread::spawn(move || {
            let mut state = p.lock().unwrap();
            state.0 += 1;
            state.1 += usize::from(pass_writer(true, state.0, 2));
        });
        {
            let mut state = pair.lock().unwrap();
            state.1 += usize::from(start_writer(state.0, 2));
            state.0 -= 1;
        }
        sender.join().unwrap();
        assert_eq!(*pair.lock().unwrap(), (1, 1));
    });
}

#[test]
fn replacing_or_taking_a_registration_cannot_steal_a_detached_callback() {
    loom::model(|| {
        let slot = Arc::new(Mutex::new(Some(0)));
        let target = slot.clone();
        let callback = thread::spawn(move || {
            let selected = claim(&mut *target.lock().unwrap());
            // A concurrent register can install a fresh observer here.
            thread::yield_now();
            selected
        });
        let target = slot.clone();
        let replacement = thread::spawn(move || {
            let retired = register(&mut *target.lock().unwrap(), 1);
            retired
        });
        let taken = claim(&mut *slot.lock().unwrap());
        let delivered = callback.join().unwrap();
        let retired = replacement.join().unwrap();
        assert_ne!(retired, Some(1));
        let remaining = claim(&mut *slot.lock().unwrap());
        let mut owned: Vec<_> = [taken, delivered, retired, remaining]
            .into_iter()
            .flatten()
            .collect();
        owned.sort_unstable();
        assert_eq!(owned, [0, 1]);
    });
}
