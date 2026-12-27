//! The publication slot and observer share a mutex. A sender can hold a
//! claimed callback while a subsequent poll observes its value.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
include!("../../../verus-async/src/waiter.rs");
#[path = "../../src/oneshot_steps.rs"]
mod steps;
#[path = "../../../verus-memory/src/transitions.rs"]
mod transitions;
use steps::*;
use transitions::*;
macro_rules! run {
    ($($item:item)*) => { $($item)* };
}
waiter_transitions!(run);

#[test]
fn repoll_replacement_abandonment_and_delivery_preserve_observers() {
    for abandoned in [false, true] {
        loom::model(move || {
            let shared = Arc::new(Mutex::new((Slot::Empty, Some(0))));
            let server = shared.clone();
            let producer = thread::spawn(move || {
                let claimed = {
                    let mut guard = server.lock().unwrap();
                    let (slot, waiting) = &mut *guard;
                    if abandoned {
                        let (old, wake) = retire(slot, waiting);
                        assert!(matches!(old, Slot::Empty));
                        wake
                    } else {
                        let (sent, wake) = complete(slot, waiting, 42);
                        assert_eq!(sent, Ok(()));
                        wake
                    }
                };
                thread::yield_now();
                claimed
            });
            let (result, replaced, cleanup) = {
                let mut guard = shared.lock().unwrap();
                let (slot, waiting) = &mut *guard;
                poll_once(slot, waiting, 1)
            };
            let delivered = producer.join().unwrap();
            let mut owners: Vec<_> = [replaced, cleanup, delivered]
                .into_iter()
                .flatten()
                .collect();
            owners.sort_unstable();
            assert_eq!(owners, [0, 1]);
            let mut guard = shared.lock().unwrap();
            let (slot, waiting) = &mut *guard;
            let result = if result == Err(TryTakeError::Empty) {
                assert_eq!(delivered, Some(1));
                let (next, prior, cleanup) = poll_once(slot, waiting, 2);
                assert_eq!((prior, cleanup), (None, Some(2)));
                next
            } else {
                result
            };
            assert_eq!(
                result,
                if abandoned {
                    Err(TryTakeError::Closed)
                } else {
                    Ok(42)
                }
            );
            assert_eq!(*waiting, None);
        });
    }
}

#[test]
fn close_racing_publication_retires_one_payload_and_observer() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new((Slot::Empty, Some(7))));
        let sender = shared.clone();
        let worker = thread::spawn(move || {
            let mut state = sender.lock().unwrap();
            let (slot, observer) = &mut *state;
            complete(slot, observer, 42)
        });
        let (retired, old) = {
            let mut state = shared.lock().unwrap();
            let (slot, observer) = &mut *state;
            retire(slot, observer)
        };
        match worker.join().unwrap() {
            (Ok(()), Some(7)) => assert!(matches!((retired, old), (Slot::Full(42), None))),
            (Err(42), None) => assert!(matches!((retired, old), (Slot::Empty, Some(7)))),
            _ => unreachable!(),
        }
    });
}

#[test]
fn exhausted_registration_racing_send_or_close_preserves_terminal_state() {
    for abandon in [false, true] {
        loom::model(move || {
            let shared = Arc::new(Mutex::new((Slot::Empty, Some(0))));
            let sender = shared.clone();
            let worker = thread::spawn(move || {
                let mut guard = sender.lock().unwrap();
                let (slot, waiting) = &mut *guard;
                if abandon {
                    retire(slot, waiting).1
                } else {
                    complete(slot, waiting, 42).1
                }
            });
            let (discarded, deferred) = {
                let mut guard = shared.lock().unwrap();
                let (slot, waiting) = &mut *guard;
                if !matches!(slot, Slot::Empty) {
                    (Some(1), true)
                } else {
                    let (result, old, cleanup) = poll_once(slot, waiting, 1);
                    assert_eq!(result, Err(TryTakeError::Empty));
                    assert_eq!(cleanup, None);
                    (old, false)
                }
            };
            let delivered = worker.join().unwrap();
            if deferred {
                assert_eq!((delivered, discarded), (Some(0), Some(1)));
            } else {
                assert_eq!((delivered, discarded), (Some(1), Some(0)));
            }
            let mut guard = shared.lock().unwrap();
            let (slot, waiting) = &mut *guard;
            let result = if abandon {
                Err(TryTakeError::Closed)
            } else {
                Ok(42)
            };
            assert_eq!(poll_once(slot, waiting, 2), (result, None, Some(2)));
        });
    }
}
