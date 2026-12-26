//! One shared control allocation with the production operations under Loom.
use loom::sync::{Arc, Mutex};
use loom::thread;
include!("../../../verus-async/src/join.rs");
include!("../../../verus-async/src/remote.rs");
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
join_transitions!(items);
remote_steps!(items);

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
            let mut state = owner.lock().unwrap();
            let retired = disarm(&mut state.0);
            let published = finish(&mut state.1, 42);
            (retired, published)
        });
        let (wake, removed) = {
            let mut state = pair.lock().unwrap();
            (disarm(&mut state.0), withdraw(&mut state.1))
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
