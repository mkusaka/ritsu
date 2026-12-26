//! Compare repeated remove-and-requeue operations at a fixed depth.
//! Predicate calls and payload width are identical for both deques.
#![forbid(unsafe_code)]
use std::{collections::VecDeque, hint::black_box, time::Instant};
use verus_memory::StealDeque;

const WIDTH: usize = 128;
const LOOPS: usize = 4096;
type Job = [usize; 8];

fn candidate(position: usize) -> impl FnMut(&Job) -> bool {
    let mut remaining = WIDTH;
    move |job| {
        black_box(job[0]);
        remaining -= 1;
        remaining == position
    }
}

fn timed(mut run: impl FnMut()) -> u128 {
    let start = Instant::now();
    for _ in 0..LOOPS {
        run();
    }
    start.elapsed().as_nanos()
}

fn main() {
    println!("position,round,operations,steal_deque_ns,vec_deque_ns");
    for position in [1, 31, 63, 120, 127] {
        let mut a = StealDeque::with_capacity(WIDTH);
        let mut b = VecDeque::with_capacity(WIDTH);
        for id in 0..WIDTH {
            a.push_back([id; 8]);
            b.push_back([id; 8]);
        }
        for round in 0..12 {
            let mut native = || {
                let value = a.steal_matching(candidate(position)).unwrap();
                a.push_back(black_box(value));
            };
            let mut reference = || {
                let index = b.iter().rposition(candidate(position)).unwrap();
                let value = b.remove(index).unwrap();
                b.push_back(black_box(value));
            };
            let (x, y) = if round % 2 == 0 {
                (timed(&mut native), timed(&mut reference))
            } else {
                let y = timed(&mut reference);
                (timed(&mut native), y)
            };
            println!("{position},{round},{LOOPS},{x},{y}");
        }
        for value in b {
            assert_eq!(a.pop_front(), Some(value));
        }
    }
}
