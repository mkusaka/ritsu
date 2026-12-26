//! One publisher, one owner, and one thief sharing a seven-entry deque.
#![forbid(unsafe_code)]
use std::{
    hint::spin_loop,
    sync::{
        atomic::{AtomicBool, Ordering},
        Barrier, Mutex,
    },
    thread,
    time::Instant,
};
use verus_memory::{AdmissionDeque, IndexQueue};

const N: usize = 128 * 512;

trait Queue: Sync {
    fn publish(&self, id: u8) -> bool;
    fn take(&self, steal: bool) -> Option<u8>;
}
impl Queue for IndexQueue {
    fn publish(&self, id: u8) -> bool {
        if id & 1 == 0 {
            self.try_push_local(id).is_ok()
        } else {
            self.try_push(id).is_ok()
        }
    }
    fn take(&self, steal: bool) -> Option<u8> {
        if steal {
            self.try_steal()
        } else {
            self.try_pop()
        }
    }
}
impl Queue for Mutex<AdmissionDeque<u8>> {
    fn publish(&self, id: u8) -> bool {
        let mut q = self.lock().unwrap();
        if q.len() == 7 {
            return false;
        }
        q.push_back(id, id & 1 != 0);
        true
    }
    fn take(&self, steal: bool) -> Option<u8> {
        let mut q = self.lock().unwrap();
        if steal {
            q.steal()
        } else {
            q.pop_front()
        }
    }
}
fn sample(q: impl Queue) -> (u128, usize) {
    let barrier = Barrier::new(3);
    let done = AtomicBool::new(false);
    let consumer = |steal| {
        let mut counts = [0usize; 128];
        barrier.wait();
        loop {
            let finished = done.load(Ordering::Acquire);
            if let Some(id) = q.take(steal) {
                counts[id as usize] += 1;
            } else if finished {
                break;
            } else {
                spin_loop();
            }
        }
        counts
    };
    thread::scope(|s| {
        let owner = s.spawn(|| consumer(false));
        let thief = s.spawn(|| consumer(true));
        barrier.wait();
        let start = Instant::now();
        for i in 0..N {
            while !q.publish((i & 127) as u8) {
                spin_loop();
            }
        }
        done.store(true, Ordering::Release);
        let local = owner.join().unwrap();
        let other = thief.join().unwrap();
        let elapsed = start.elapsed().as_nanos();
        for i in 0..128 {
            assert_eq!(local[i] + other[i], N / 128);
            if i & 1 == 0 {
                assert_eq!(other[i], 0);
            }
        }
        (elapsed, other.iter().sum())
    })
}
fn main() {
    println!("round,jobs,index_ns,index_stolen,mutex_admission_ns,mutex_stolen");
    for i in 0..13 {
        let a = || sample(IndexQueue::new());
        let b = || sample(Mutex::new(AdmissionDeque::with_capacity(7)));
        let ((x, xa), (y, ya)) = if i % 2 == 0 {
            (a(), b())
        } else {
            let y = b();
            (a(), y)
        };
        println!("{i},{N},{x},{xa},{y},{ya}");
    }
}
