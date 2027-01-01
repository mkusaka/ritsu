//! Kani checks the native pointer adapter, not the right to acquire it.
#![allow(dead_code)]
#[path = "../../crates/ritsu/src/core/task/cell.rs"]
mod cell;
#[path = "../../crates/ritsu/src/sys/native.rs"]
mod sys;

#[kani::proof]
fn replace_one_waker_slot() {
    let old: [Option<u32>; 2] = kani::any();
    let new: Option<u32> = kani::any();
    let i = usize::from(kani::any::<bool>());
    let slots = [cell::Cell::new(old[0]), cell::Cell::new(old[1])];
    let mut owner = cell::Owned::new(&slots[i]);
    assert_eq!(owner.replace(new), old[i]);
    owner.end();
    let mut next = cell::Owned::new(&slots[i]);
    assert_eq!(next.replace(None), new);
    assert_eq!(next.replace(None), None);
    assert_eq!(cell::Owned::new(&slots[1 - i]).replace(None), old[1 - i]);
}

// The proof harness supplies these modules at its root.
mod moving_core {
    pub(crate) use crate::*;
}
