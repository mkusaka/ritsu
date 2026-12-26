//! The publication slot and observer have distinct mutexes. The sender
//! may have claimed an earlier observer while a later poll checks readiness.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
include!("../../../verus-memory/src/transitions.rs");
include!("../../../verus-async/src/waiter.rs");
macro_rules! run {
    ($($item:item)*) => { $($item)* };
}
waiter_transitions!(run);
slot_transitions!(run);

#[test]
fn repoll_replacement_abandonment_and_delivery_preserve_observers() {
    for abandoned in [false, true] {
        loom::model(move || {
            let observer = Arc::new(Mutex::new(Some(0)));
            let value = Arc::new(Mutex::new(Slot::Empty));
            let server = value.clone();
            let callback = observer.clone();
            let producer = thread::spawn(move || {
                if abandoned {
                    assert!(matches!(close(&mut *server.lock().unwrap()), Slot::Empty));
                } else {
                    assert_eq!(publish(&mut *server.lock().unwrap(), 42), Ok(()));
                }
                let claimed = claim(&mut *callback.lock().unwrap());
                thread::yield_now();
                claimed
            });

            let replaced = register(&mut *observer.lock().unwrap(), 1);
            let result = take(&mut *value.lock().unwrap());
            let removed = if result != Err(TryTakeError::Empty) {
                claim(&mut *observer.lock().unwrap())
            } else {
                None
            };
            let delivered = producer.join().unwrap();
            let mut owners: Vec<_> = [replaced, removed, delivered]
                .into_iter()
                .flatten()
                .collect();
            owners.sort_unstable();
            assert_eq!(owners, [0, 1]);
            let result = if result == Err(TryTakeError::Empty) {
                assert_eq!(delivered, Some(1));
                take(&mut *value.lock().unwrap())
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
            assert_eq!(claim(&mut *observer.lock().unwrap()), None);
        });
    }
}
