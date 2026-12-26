//! Inline byte-ticket FIFO against a preallocated queue with the same bound.
#![forbid(unsafe_code)]
use concurrent_queue::ConcurrentQueue;
use std::{hint::black_box, time::Instant};
use verus_memory::tickets::{Word, CAPACITY};

trait Tickets {
    fn offer(&self, value: u8);
    fn take(&self) -> u8;
}
impl Tickets for Word {
    fn offer(&self, value: u8) {
        self.try_send(value).unwrap();
    }
    fn take(&self) -> u8 {
        self.try_recv().unwrap()
    }
}
impl Tickets for ConcurrentQueue<u8> {
    fn offer(&self, value: u8) {
        self.push(value).unwrap();
    }
    fn take(&self) -> u8 {
        self.pop().unwrap()
    }
}

const BATCHES: usize = 8192;
fn measure(q: impl Tickets, width: usize) -> u128 {
    let start = Instant::now();
    for i in 0..BATCHES {
        let base = black_box(i * width);
        for j in 0..width {
            q.offer((base + j) as u8);
        }
        for j in 0..width {
            assert_eq!(q.take(), (base + j) as u8);
        }
    }
    start.elapsed().as_nanos()
}
fn main() {
    println!("round,width,jobs,word_ns,concurrent_ns");
    for width in [1, CAPACITY] {
        for round in 0..13 {
            let word = || measure(Word::new(), width);
            let queue = || measure(ConcurrentQueue::bounded(CAPACITY), width);
            let (a, b) = if round % 2 == 0 {
                (word(), queue())
            } else {
                let b = queue();
                (word(), b)
            };
            println!("{round},{width},{},{a},{b}", BATCHES * width);
        }
    }
}
