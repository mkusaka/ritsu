//! One shared control allocation with the production operations under Loom.
use loom::sync::{Arc, Mutex};
use loom::thread;
#[allow(dead_code)]
#[path = "../../../verus-async/src/join.rs"]
mod join;
use join::*;
#[allow(dead_code)]
#[path = "../../../verus-async/src/remote.rs"]
mod remote;
use remote::*;
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }

#[test]
fn cancellation_and_rearming_cannot_lose_both_wakers() {
    loom::model(|| {
        let cell = Arc::new(Mutex::new(Some(Some(1u8))));
        let writer = cell.clone();
        let child = thread::spawn(move || arm(&mut writer.lock().unwrap(), 2));
        let selected = disarm(&mut cell.lock().unwrap());
        let (run, retired) = child.join().unwrap();
        assert_eq!(
            (selected, retired),
            if run {
                (Some(2), Some(1))
            } else {
                (Some(1), Some(2))
            }
        );
        assert!(disarm(&mut cell.lock().unwrap()).is_none());
    })
}

#[test]
fn completion_and_withdrawal_destroy_exactly_one_result() {
    loom::model(|| {
        let pair = Arc::new(Mutex::new((
            Some(Some(1u8)),
            Slot::<usize, u8>::Waiting(Some(2)),
        )));
        let owner = pair.clone();
        let child = thread::spawn(move || {
            let (worker, slot) = &mut *owner.lock().unwrap();
            resolve_pair(worker, slot, 42)
        });
        let (wake, removed) = {
            let (worker, slot) = &mut *pair.lock().unwrap();
            withdraw_pair(worker, slot)
        };
        let (retired, published) = child.join().unwrap();
        match removed {
            Slot::Finished(42) => {
                assert_eq!((wake, retired, published), (None, Some(1), Ok(Some(2))))
            }
            Slot::Waiting(Some(2)) => {
                assert_eq!((wake, retired, published), (Some(1), None, Err(42)))
            }
            _ => panic!("invalid withdrawal"),
        }
        assert!(matches!(pair.lock().unwrap().1, Slot::Taken));
    })
}

include!("../../src/runtime/cleanup_steps.rs");
cleanup_steps!(items);

#[test]
fn failed_cleanup_displaces_the_output_even_if_observer_withdraws() {
    loom::model(|| {
        let slot = Arc::new(Mutex::new(Slot::<Result<u8, ()>, u8>::Waiting(Some(1))));
        let producer = slot.clone();
        let owner = thread::spawn(move || {
            let (result, rejected) = after_cleanup(Ok(42), Err(()), false);
            let outcome = finish(&mut producer.lock().unwrap(), result);
            assert_eq!(rejected, Some(Ok(42)));
            outcome
        });
        let taken = withdraw(&mut slot.lock().unwrap());
        match (taken, owner.join().unwrap()) {
            (Slot::Waiting(Some(1)), Err(Err(()))) | (Slot::Finished(Err(())), Ok(Some(1))) => {}
            _ => panic!("invalid cancellation or duplicate publication"),
        }
        assert!(matches!(*slot.lock().unwrap(), Slot::Taken));
    })
}
