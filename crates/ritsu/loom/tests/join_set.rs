//! Shared join-slot and completion FIFO operations under concurrent
//! resolution, initial probing and cancellation of the parent wait.
#![allow(dead_code)]
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
#[path = "../../../verus-async/src/join.rs"]
mod join;
use join::*;
#[path = "../../../verus-async/src/completion_queue.rs"]
mod completion_queue;
use completion_queue::*;
macro_rules! items { ($($i:item)*) => { $($i)* }; }

#[test]
fn child_finish_racing_initial_probe_delivers_once() {
    loom::model(|| {
        let slot = Arc::new(Mutex::new(Slot::<u8, u64>::Waiting(None)));
        let queue = Arc::new(Mutex::new((VecDeque::<u64>::new(), None::<u8>)));
        let result = slot.clone();
        let ready = queue.clone();
        let child = thread::spawn(move || {
            let observer = finish(&mut result.lock().unwrap(), 42).unwrap();
            if let Some(key) = observer {
                let (q, waiter) = &mut *ready.lock().unwrap();
                publish(q, waiter, key)
            } else {
                None
            }
        });
        let (first, _) = observe(&mut slot.lock().unwrap(), Some(9));
        if let Slot::Finished(value) = first {
            assert_eq!(value, 42);
            assert_eq!(child.join().unwrap(), None);
        } else {
            let fast = take_ready(&mut queue.lock().unwrap().0);
            let key = fast.or_else(|| {
                let (q, waiter) = &mut *queue.lock().unwrap();
                select(q, waiter, 1).0
            });
            let wake = child.join().unwrap();
            if key.is_none() {
                assert_eq!(wake, Some(1));
                assert_eq!(take_ready(&mut queue.lock().unwrap().0), Some(9));
            } else {
                assert_eq!((key, wake), (Some(9), None));
            }
            assert!(matches!(
                observe(&mut slot.lock().unwrap(), None).0,
                Slot::Finished(42)
            ));
        }
        assert!(queue.lock().unwrap().0.is_empty());
        assert!(matches!(
            observe(&mut slot.lock().unwrap(), None).0,
            Slot::Taken
        ));
    });
}

#[test]
fn two_completions_with_abandoned_parent_preserve_both_keys() {
    loom::model(|| {
        let queue = Arc::new(Mutex::new((VecDeque::new(), Some(1u8))));
        let mut workers = Vec::new();
        for key in 1..=2 {
            let ready = queue.clone();
            workers.push(thread::spawn(move || {
                let (q, waiter) = &mut *ready.lock().unwrap();
                publish(q, waiter, key)
            }));
        }
        let mut claimed = queue.lock().unwrap().1.take().is_some() as usize;
        for worker in workers {
            claimed += worker.join().unwrap().is_some() as usize;
        }
        assert_eq!(claimed, 1);
        let (q, waiter) = &mut *queue.lock().unwrap();
        let first = select(q, waiter, 2).0.unwrap();
        let second = select(q, waiter, 2).0.unwrap();
        assert!(first != second && q.is_empty() && waiter.is_none());
    });
}

#[test]
fn abandoning_a_borrowed_front_races_finish_without_consuming_it() {
    loom::model(|| {
        let slot = Arc::new(Mutex::new(Slot::<u8, u64>::Waiting(Some(1))));
        let worker = slot.clone();
        let child = thread::spawn(move || finish(&mut worker.lock().unwrap(), 42).unwrap());
        let mut group = VecDeque::from([slot, Arc::new(Mutex::new(Slot::Finished(7)))]);
        let front = group.front().unwrap();
        let retired = unregister(&mut front.lock().unwrap());
        let wake = child.join().unwrap();
        assert!(matches!((retired, wake), (Some(1), None) | (None, Some(1))));
        for expected in [42, 7] {
            let (result, unused) = observe(&mut group.front().unwrap().lock().unwrap(), Some(2));
            assert!(matches!(result, Slot::Finished(n) if n == expected));
            assert_eq!(unused, Some(2));
            let handle = take_ready(&mut group).unwrap();
            assert!(matches!(*handle.lock().unwrap(), Slot::Taken));
        }
        assert!(group.is_empty());
    });
}

include!("../../../verus-async/src/receipt.rs");
receipt_steps!(items);

#[test]
fn completion_racing_observation_releases_one_strong_receipt() {
    loom::model(|| {
        let worker = Arc::new(Mutex::new(Slot::<u8, u8>::Waiting(None)));
        let mut handle = Some(worker.clone());
        let child = thread::spawn(move || finish(&mut worker.lock().unwrap(), 42).unwrap());
        let (keep, register) = registration_plan(&handle.as_ref().unwrap().lock().unwrap(), false);
        assert!(!keep);
        let (prev, _) = observe(
            &mut handle.as_ref().unwrap().lock().unwrap(),
            register.then_some(1),
        );
        let retired = release_receipt(&mut handle, &prev);
        let wake = child.join().unwrap();
        let released = match prev {
            Slot::Waiting(_) => {
                assert!(retired.is_none());
                assert_eq!(wake, Some(1));
                let (ready, _) = observe(&mut handle.as_ref().unwrap().lock().unwrap(), Some(2));
                assert!(matches!(ready, Slot::Finished(42)));
                release_receipt(&mut handle, &ready).unwrap()
            }
            Slot::Finished(42) => {
                assert_eq!(wake, None);
                retired.unwrap()
            }
            _ => panic!("lost result"),
        };
        assert!(handle.is_none());
        assert_eq!(Arc::strong_count(&released), 1);
        assert!(matches!(*released.lock().unwrap(), Slot::Taken));
    });
}
