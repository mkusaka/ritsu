#![cfg(target_has_atomic = "64")]
use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
};
use verus_memory::BoxQueue;
struct Probe(Arc<AtomicUsize>);
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}
#[test]
fn full_and_shutdown_preserve_ownership() {
    let count = Arc::new(AtomicUsize::new(0));
    let q = BoxQueue::new();
    for _ in 0..7 {
        assert!(q.try_push(Box::new(Probe(count.clone()))).is_ok());
    }
    let last = Box::new(Probe(count.clone()));
    let identity = std::ptr::from_ref(last.as_ref());
    let returned = q.try_push(last).unwrap_err();
    assert_eq!(identity, std::ptr::from_ref(returned.as_ref()));
    drop(returned);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    drop(q);
    assert_eq!(count.load(Ordering::Relaxed), 8);
}
#[test]
fn zst_and_send_only_payloads() {
    let unit = BoxQueue::new();
    for _ in 0..7 {
        unit.try_push(Box::new(())).unwrap();
    }
    for _ in 0..7 {
        assert!(unit.try_pop().is_some());
    }
    let q = BoxQueue::new();
    thread::scope(|scope| {
        scope.spawn(|| q.try_push(Box::new(Cell::new(4))).unwrap());
    });
    assert_eq!(q.try_pop().unwrap().get(), 4);
}
#[test]
fn concurrent_recycling_with_multiple_consumers() {
    let q = BoxQueue::new();
    let n = if cfg!(miri) { 4 } else { 1024 };
    thread::scope(|scope| {
        let mut consumers = Vec::new();
        for k in 0..3 {
            let queue = &q;
            scope.spawn(move || {
                for i in 0..n {
                    let mut b = Box::new(i + k * n);
                    while let Err(value) = queue.try_push(b) {
                        b = value;
                        thread::yield_now();
                    }
                }
            });
            consumers.push(scope.spawn(|| {
                let mut received = vec![];
                while received.len() < n {
                    if let Some(b) = q.try_pop() {
                        received.push(*b);
                    } else {
                        thread::yield_now();
                    }
                }
                received
            }));
        }
        let mut result: Vec<_> = consumers
            .into_iter()
            .flat_map(|j| j.join().unwrap())
            .collect();
        result.sort_unstable();
        assert_eq!(result, (0..n * 3).collect::<Vec<_>>());
    });
    assert!(q.try_pop().is_none());
}
