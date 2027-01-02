use std::{
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

#[inline(never)]
pub fn work(n: usize) -> usize {
    let mut acc = 0usize;
    for i in 0..black_box(n) {
        acc = black_box(acc.rotate_left(3).wrapping_add(i));
    }
    acc
}

pub fn batches(kind: &str) -> usize {
    static PHASE: AtomicUsize = AtomicUsize::new(0);
    match kind {
        "equal" => 1_000,
        "loss3" => 1_030,
        "loss15" => 1_150,
        "fast" => 850,
        "slow" => 1_150,
        "bimodal" => [850, 1_150][(PHASE.fetch_add(1, Relaxed) / 32) % 2],
        _ => panic!("unknown plant"),
    }
}
