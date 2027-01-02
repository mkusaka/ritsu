//! Three actual call sites for the ARM64 measurement receipt, outside the timed workload.
use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn ritsu_lse_add(word: &AtomicU64) -> u64 {
    word.fetch_add(1, Relaxed)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn ritsu_lse_cas(word: &AtomicU32) -> bool {
    word.compare_exchange(1, 2, Acquire, Relaxed).is_ok()
}

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn ritsu_lse_swap(word: &AtomicU32) -> u32 {
    word.swap(3, Release)
}

pub fn run() {
    let add = AtomicU64::new(0);
    let word = AtomicU32::new(1);
    assert_eq!(ritsu_lse_add(std::hint::black_box(&add)), 0);
    assert!(ritsu_lse_cas(std::hint::black_box(&word)));
    assert_eq!(ritsu_lse_swap(std::hint::black_box(&word)), 2);
    assert_eq!(add.load(Relaxed), 1);
    assert_eq!(word.load(Relaxed), 3);
}
