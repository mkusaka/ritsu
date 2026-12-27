use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
include!("../../src/primitives/reset_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
reset_steps!(run);

#[test]
fn set_reset_and_registration_share_one_linearization_order() {
    loom::model(|| {
        let gate = Arc::new(Mutex::new((
            BTreeMap::<u128, Option<usize>>::new(),
            false,
            0,
        )));
        let other = gate.clone();
        let publisher = thread::spawn(move || {
            let mut guard = other.lock().unwrap();
            let (q, flag, _) = &mut *guard;
            let batch = raise(q, flag).unwrap();
            drop(guard);
            assert!(reset_flag(&mut other.lock().unwrap().1));
            batch
        });
        let id = {
            let mut guard = gate.lock().unwrap();
            let (q, flag, next) = &mut *guard;
            enter(q, next, *flag)
        };
        let batch = publisher.join().unwrap();
        let guard = gate.lock().unwrap();
        assert!(!guard.1);
        assert_eq!(
            usize::from(batch.contains_key(&id))
                + usize::from(id == u128::MAX)
                + usize::from(guard.0.contains_key(&id)),
            1
        );
    });
}

#[test]
fn auto_set_and_consume_preserve_one_credit() {
    loom::model(|| {
        let state = Arc::new(Mutex::new(1usize));
        let other = state.clone();
        let producer = thread::spawn(move || {
            let mut free = other.lock().unwrap();
            let merged = merge_signal(true, *free);
            if !merged {
                *free += 1;
            }
            merged
        });
        assert!(take_signal(&mut state.lock().unwrap()));
        let merged = producer.join().unwrap();
        let mut free = state.lock().unwrap();
        assert!(*free <= 1);
        assert_eq!(take_signal(&mut free), !merged);
        assert!(!take_signal(&mut free));
    });
}
