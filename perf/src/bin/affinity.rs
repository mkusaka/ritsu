//! Matched arbitration only. No user payload or parking is included.
#![forbid(unsafe_code)]
use std::{hint::black_box, sync::Mutex, time::Instant};
use verus_memory::{AdmissionDeque, IndexQueue};

const BATCHES: usize = 8192;
trait Queue {
    fn publish(&self, id: u8, movable: bool);
    fn local(&self) -> Option<u8>;
    fn steal(&self) -> Option<u8>;
}
impl Queue for IndexQueue {
    fn publish(&self, id: u8, movable: bool) {
        if movable {
            self.try_push(id)
        } else {
            self.try_push_local(id)
        }
        .unwrap();
    }
    fn local(&self) -> Option<u8> {
        self.try_pop()
    }
    fn steal(&self) -> Option<u8> {
        self.try_steal()
    }
}
impl Queue for Mutex<AdmissionDeque<u8>> {
    fn publish(&self, id: u8, movable: bool) {
        self.lock().unwrap().push_back(id, movable);
    }
    fn local(&self) -> Option<u8> {
        self.lock().unwrap().pop_front()
    }
    fn steal(&self) -> Option<u8> {
        self.lock().unwrap().steal()
    }
}
fn sample(q: impl Queue) -> u128 {
    let start = Instant::now();
    let mut sum = 0usize;
    for i in 0..BATCHES {
        let base = black_box((i % 16) as u8 * 8);
        for id in 0..7 {
            q.publish(base + id, id % 2 == 1);
        }
        for id in [5, 3, 1] {
            let v = q.steal().unwrap();
            assert_eq!(v, base + id);
            sum += v as usize;
        }
        assert!(q.steal().is_none());
        for id in [0, 2, 4, 6] {
            let v = q.local().unwrap();
            assert_eq!(v, base + id);
            sum += v as usize;
        }
    }
    black_box(sum);
    start.elapsed().as_nanos()
}
fn main() {
    println!("round,jobs,index_ns,mutex_admission_ns");
    for i in 0..13 {
        let a = || sample(IndexQueue::new());
        let b = || sample(Mutex::new(AdmissionDeque::with_capacity(7)));
        let (x, y) = if i % 2 == 0 {
            (a(), b())
        } else {
            let y = b();
            (a(), y)
        };
        println!("{i},{},{x},{y}", BATCHES * 7);
    }
}
