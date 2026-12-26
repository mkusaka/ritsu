#![cfg(target_has_atomic = "64")]
use loom::{sync, thread};
use sync::Arc;
mod queue {
    include!("../../src/box_queue.rs");
}
use queue::BoxQueue;

#[test]
fn racing_consumers_claim_exactly_once() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        assert_eq!(BoxQueue::<usize>::CAPACITY, 7);
        q.try_push(Box::new(42usize)).unwrap();
        let other = q.clone();
        let h = thread::spawn(move || other.try_pop());
        let a = q.try_pop();
        let b = h.join().unwrap();
        assert_eq!(a.is_some(), b.is_none());
        assert_eq!(*a.or(b).unwrap(), 42);
        q.try_push(Box::new(9)).unwrap();
        assert_eq!(*q.try_pop().unwrap(), 9);
    });
}

#[test]
fn concurrent_publication_retains_both_values() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        let other = q.clone();
        let h = thread::spawn(move || other.try_push(Box::new(1)).unwrap());
        q.try_push(Box::new(2)).unwrap();
        h.join().unwrap();
        let a = *q.try_pop().unwrap();
        let b = *q.try_pop().unwrap();
        assert_eq!(a + b, 3);
        assert_ne!(a, b);
    });
}

#[test]
fn reuse_cannot_hide_the_first_publication() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        q.try_push(Box::new(3)).unwrap();
        let producer = q.clone();
        let h = thread::spawn(move || producer.try_push(Box::new(8)).unwrap());
        assert_eq!(*q.try_pop().unwrap(), 3);
        let observed = q.try_pop();
        h.join().unwrap();
        assert_eq!(*observed.or_else(|| q.try_pop()).unwrap(), 8);
        assert!(q.try_pop().is_none());
    });
}
