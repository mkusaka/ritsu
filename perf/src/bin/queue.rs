//! Matched seven-slot queue runs. Exclude allocation, drop and startup
//! by prebuilding boxes, receiver buffers and threads.
#![forbid(unsafe_code)]
use concurrent_queue::ConcurrentQueue;
use std::borrow::Borrow;
use std::{
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};
use verus_memory::{BoxQueue, InlineQueue};

trait Queue: Sync {
    type Item: From<usize> + Borrow<usize> + Send;
    fn push(&self, item: Self::Item) -> Result<(), Self::Item>;
    fn pop(&self) -> Option<Self::Item>;
}
impl<T: From<usize> + Borrow<usize> + Send> Queue for ConcurrentQueue<T> {
    type Item = T;
    fn push(&self, item: Self::Item) -> Result<(), Self::Item> {
        self.push(item).map_err(|e| e.into_inner())
    }
    fn pop(&self) -> Option<Self::Item> {
        self.pop().ok()
    }
}
impl Queue for BoxQueue<usize> {
    type Item = Box<usize>;
    fn push(&self, item: Self::Item) -> Result<(), Self::Item> {
        self.try_push(item)
    }
    fn pop(&self) -> Option<Self::Item> {
        self.try_pop()
    }
}
impl Queue for InlineQueue<usize> {
    type Item = usize;
    fn push(&self, item: usize) -> Result<(), usize> {
        self.try_push(item)
    }
    fn pop(&self) -> Option<usize> {
        self.try_pop()
    }
}
const PER_THREAD: usize = 4096;
fn run<Q: Queue>(queue: Q, pairs: usize) -> Duration {
    let ready = Barrier::new(2 * pairs + 1);
    let start = Barrier::new(2 * pairs + 1);
    let end = Barrier::new(2 * pairs + 1);
    let q = &queue;
    let (r, s, e) = (&ready, &start, &end);
    thread::scope(|scope| {
        let mut readers = vec![];
        for id in 0..pairs {
            scope.spawn(move || {
                let values: Vec<_> = (id * PER_THREAD..(id + 1) * PER_THREAD)
                    .map(Q::Item::from)
                    .collect();
                r.wait();
                s.wait();
                for mut item in values {
                    while let Err(back) = q.push(item) {
                        item = back;
                        std::hint::spin_loop();
                    }
                }
                e.wait();
            });
            readers.push(scope.spawn(move || {
                let mut out = Vec::with_capacity(PER_THREAD);
                r.wait();
                s.wait();
                while out.len() < PER_THREAD {
                    if let Some(item) = q.pop() {
                        out.push(item);
                    } else {
                        std::hint::spin_loop();
                    }
                }
                e.wait();
                out
            }));
        }
        r.wait();
        let t = Instant::now();
        s.wait();
        e.wait();
        let elapsed = t.elapsed();
        let mut result: Vec<_> = readers
            .into_iter()
            .flat_map(|j| j.join().unwrap())
            .map(|v| *v.borrow())
            .collect();
        result.sort_unstable();
        assert!(result.into_iter().eq(0..pairs * PER_THREAD));
        elapsed
    })
}
fn main() {
    let inline = std::env::args().nth(1).as_deref() == Some("--inline");
    let layout = if inline { "inline" } else { "box" };
    println!("pairs,round,transfers,{layout}_queue_ns,concurrent_queue_ns");
    for n in [1, 2, 4] {
        for round in 0..8 {
            let candidate = || {
                if inline {
                    run(InlineQueue::new(), n)
                } else {
                    run(BoxQueue::new(), n)
                }
            };
            let reference = || {
                if inline {
                    run(ConcurrentQueue::<usize>::bounded(7), n)
                } else {
                    run(ConcurrentQueue::<Box<usize>>::bounded(7), n)
                }
            };
            let (a, b) = if round % 2 == 0 {
                (candidate(), reference())
            } else {
                let b = reference();
                (candidate(), b)
            };
            println!(
                "{n},{round},{},{},{}",
                n * PER_THREAD,
                a.as_nanos(),
                b.as_nanos()
            );
        }
    }
}
