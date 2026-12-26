//! Time ordinary and expired upgrades separately. Each live upgrade
//! includes dropping the temporary owner. Exclude construction.
#![forbid(unsafe_code)]
use std::{hint::black_box, sync::Arc, time::Instant};
use verus_memory::StrongWithWeak;
const N: usize = 16384;
fn measure<T>(f: impl Fn() -> Option<T>, live: bool) -> u128 {
    let start = Instant::now();
    for _ in 0..N {
        let held = black_box(f());
        assert_eq!(held.is_some(), live);
    }
    start.elapsed().as_nanos()
}
fn native() -> (u128, u128) {
    let owner = StrongWithWeak::new(41usize);
    let weak = owner.downgrade();
    let live = measure(|| weak.upgrade(), true);
    drop(owner);
    (live, measure(|| weak.upgrade(), false))
}
fn reference() -> (u128, u128) {
    let owner = Arc::new(41usize);
    let weak = Arc::downgrade(&owner);
    let live = measure(|| weak.upgrade(), true);
    drop(owner);
    (live, measure(|| weak.upgrade(), false))
}
fn main() {
    println!("round,attempts,native_live_ns,native_dead_ns,std_live_ns,std_dead_ns");
    for i in 0..13 {
        let ((a, b), (c, d)) = if i % 2 == 0 {
            (native(), reference())
        } else {
            let v = reference();
            (native(), v)
        };
        println!("{i},{N},{a},{b},{c},{d}");
    }
}
