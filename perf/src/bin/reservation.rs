//! Measure the pure seven-cell reservation decision. The CAS is excluded.
#![forbid(unsafe_code)]
use std::{hint::black_box, time::Instant};
use verus_memory::IndexQueue;

fn branch(bits: u8) -> Option<(u8, u8)> {
    if bits == 0 || bits >= 128 {
        return None;
    }
    let index = if bits & 1 != 0 {
        0u8
    } else if bits & 2 != 0 {
        1u8
    } else if bits & 4 != 0 {
        2u8
    } else if bits & 8 != 0 {
        3u8
    } else if bits & 16 != 0 {
        4u8
    } else if bits & 32 != 0 {
        5u8
    } else {
        6u8
    };
    Some((index, bits & !(1u8 << index)))
}

const LEN: usize = 8192;
const REPEATS: usize = 128;
fn run(values: &[u8], choose: impl Fn(u8) -> Option<(u8, u8)>) -> u128 {
    let start = Instant::now();
    for _ in 0..REPEATS {
        for &v in values {
            black_box(choose(black_box(v)));
        }
    }
    start.elapsed().as_nanos()
}
fn compare(name: &str, masks: &[u8]) {
    for round in 0..12 {
        let current = || run(masks, IndexQueue::reserve_mask);
        let previous = || run(masks, branch);
        let (a, b) = if round % 2 == 0 {
            (current(), previous())
        } else {
            let b = previous();
            (current(), b)
        };
        println!("{name},{round},{},{a},{b}", LEN * REPEATS);
    }
}
fn main() {
    for bits in 0..=u8::MAX {
        assert_eq!(IndexQueue::reserve_mask(bits), branch(bits));
    }
    println!("pattern,round,decisions,index_ns,branch_ns");
    compare("empty", &[127u8; LEN]);
    let cycle: Vec<_> = (0..LEN).map(|i| 127u8 & (127u8 << (i % 7))).collect();
    compare("filling", &cycle);
    let mut seed = 13u32;
    let varied: Vec<_> = (0..LEN)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 17) % 127 + 1) as u8
        })
        .collect();
    compare("varied", &varied);
}
