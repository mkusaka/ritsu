//! The publication slot and observer share a mutex. A sender can hold a
//! claimed callback while a subsequent poll observes its value.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
include!("../../../verus-memory/src/transitions.rs");
include!("../../../verus-async/src/waiter.rs");
include!("../../src/oneshot_steps.rs");
macro_rules! run {
    ($($item:item)*) => { $($item)* };
}
waiter_transitions!(run);
slot_transitions!(run);
oneshot_steps!(run);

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
