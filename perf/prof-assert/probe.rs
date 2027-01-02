//! Same-executable control. PROF_DOSE adds a percent of the base loop count to
//! the planted leaf, without changing the argument vector or the operation count.
use std::{hint::black_box, thread, time::Duration};

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn profassert_planted(n: u64) -> u64 {
    let mut state = 1u64;
    for i in 0..n {
        state = black_box(state.wrapping_add(i).rotate_left(5));
    }
    state
}

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn profassert_background(n: u64) -> u64 {
    let mut state = 1u64;
    for i in 0..n {
        state = black_box(state.wrapping_add(i).rotate_left(9));
    }
    state
}

fn main() {
    let n = std::env::args().nth(1).unwrap().parse::<u64>().unwrap();
    let dose = std::env::var("PROF_DOSE")
        .map(|dose| dose.parse::<u64>().unwrap())
        .unwrap_or(0);
    assert!((10..=1_000_000_000).contains(&n) && dose <= 10);
    let worker = thread::Builder::new()
        .name("control-worker".into())
        .spawn(move || {
            let value = profassert_planted(n / 10 + n * dose / 100);
            thread::sleep(Duration::from_millis(25));
            value
        })
        .unwrap();
    let value = profassert_background(n);
    black_box(value ^ worker.join().unwrap());
    println!("ok,{n},{dose}");
}
