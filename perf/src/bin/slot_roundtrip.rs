//! Same-owner fast path for a cell and a queue built from those cells.
//! Compare release binaries from the revisions under test.
#![forbid(unsafe_code)]
use std::{hint::black_box, time::Instant};
use verus_memory::{AtomicSlot, InlineQueue};
const N: usize = 262144;
fn time(mut f: impl FnMut(usize) -> usize) -> u128 {
    let start = Instant::now();
    for i in 0..N {
        assert_eq!(f(black_box(i)), i);
    }
    start.elapsed().as_nanos()
}
fn main() {
    let cell = AtomicSlot::new();
    let queue = InlineQueue::new();
    println!("round,operations,cell_ns,queue_ns");
    for round in 0..12 {
        let c = time(|i| {
            cell.try_push(i).unwrap();
            cell.try_pop().unwrap()
        });
        let q = time(|i| {
            queue.try_push(i).unwrap();
            queue.try_pop().unwrap()
        });
        println!("{round},{N},{c},{q}");
    }
}
