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
use lock_steps::{exclusive, restore, withdraw};
#[path = "../../../verus-async/src/waiter.rs"]
mod waiter;
use waiter::{claim, register};
include!("../../src/permit_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $($i)* };
}
permit_steps!(run);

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
        assert!(exclusive(Arc::strong_count(&cell)));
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
