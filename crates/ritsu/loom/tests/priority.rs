use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
#[path = "../../src/channel/priority_steps.rs"]
mod priority_steps;
use priority_steps::{enqueue, reset_after_extract};
#[test]
fn raced_priorities_and_equal_arrivals_use_commit_order() {
    loom::model(|| {
        let state = Arc::new(Mutex::new((BTreeMap::new(), 0, false)));
        let peer = state.clone();
        let insert = thread::spawn(move || {
            let mut state = peer.lock().unwrap();
            let (q, n, closed) = &mut *state;
            let serial = *n;
            assert!(!enqueue(q, n, closed, 17, serial));
        });
        {
            let mut state = state.lock().unwrap();
            let (q, n, closed) = &mut *state;
            let serial = *n;
            assert!(!enqueue(q, n, closed, 17, serial));
            assert!(!enqueue(q, n, closed, 255, 42));
        }
        insert.join().unwrap();
        let mut state = state.lock().unwrap();
        assert_eq!(extract(&mut state.0).unwrap().1, (255, 42));
        let (_, (_, a)) = extract(&mut state.0).unwrap();
        let (_, (_, b)) = extract(&mut state.0).unwrap();
        assert!(a < b);
        assert!(state.0.is_empty());
    });
}
#[test]
fn exhaustion_never_wraps_or_replaces_a_message() {
    let mut q = BTreeMap::new();
    let mut n = u64::MAX - 1;
    let mut closed = false;
    assert!(!enqueue(&mut q, &mut n, &mut closed, 0, 1));
    assert!(enqueue(&mut q, &mut n, &mut closed, 0, 2));
    assert_eq!(n, u64::MAX);
    assert_eq!(q.len(), 2);
    assert!(closed);
    assert_eq!(extract(&mut q).unwrap().1, (0, 1));
    reset_after_extract(&mut n, q.is_empty());
    assert_eq!(n, u64::MAX);
    assert_eq!(extract(&mut q).unwrap().1, (0, 2));
    reset_after_extract(&mut n, q.is_empty());
    assert_eq!(n, 0);
    assert!(closed);
}
