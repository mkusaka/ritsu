//! Fixed-horizon register, cancel one quarter, and drain in order.
#![forbid(unsafe_code)]
use std::{collections::BTreeMap, hint::black_box, num::NonZeroUsize, time::Instant};
use verus_memory::TimingWheel;

const WIDTH: u64 = 1024;
const BATCHES: u64 = 128;

fn tick(i: u64) -> u64 {
    (i * 577) % WIDTH + 1
}

fn wheel(n: u64) -> (u128, u64) {
    let mut queue = TimingWheel::new(0, NonZeroUsize::new(WIDTH as usize).unwrap());
    let mut keys = Vec::with_capacity(n as usize);
    let mut hash = 0u64;
    let start = Instant::now();
    for turn in 0..BATCHES {
        for i in 0..n {
            keys.push(queue.insert(turn * WIDTH + tick(i), black_box(i)).unwrap());
        }
        for key in keys.drain(..).step_by(4) {
            black_box(queue.cancel(key).unwrap());
        }
        for i in queue.advance((turn + 1) * WIDTH) {
            hash = hash.wrapping_mul(37).wrapping_add(i);
        }
    }
    (start.elapsed().as_nanos(), hash)
}
fn tree(n: u64) -> (u128, u64) {
    let mut queue = BTreeMap::new();
    let mut keys = Vec::with_capacity(n as usize);
    let mut hash = 0u64;
    let start = Instant::now();
    for turn in 0..BATCHES {
        for i in 0..n {
            let key = (turn * WIDTH + tick(i), i);
            queue.insert(key, black_box(i));
            keys.push(key);
        }
        for key in keys.drain(..).step_by(4) {
            black_box(queue.remove(&key).unwrap());
        }
        let mut due = Vec::new();
        while let Some((_, i)) = queue.pop_first() {
            due.push(i);
        }
        for i in due {
            hash = hash.wrapping_mul(37).wrapping_add(i);
        }
    }
    (start.elapsed().as_nanos(), hash)
}
fn main() {
    println!("batch,round,registrations,wheel_ns,tree_ns");
    for batch in [8, 1024, 4096] {
        for round in 0..10 {
            let (a, b) = if round % 2 == 0 {
                (wheel(batch), tree(batch))
            } else {
                let b = tree(batch);
                (wheel(batch), b)
            };
            assert_eq!(a.1, b.1);
            println!("{batch},{round},{},{},{}", batch * BATCHES, a.0, b.0);
        }
    }
}
