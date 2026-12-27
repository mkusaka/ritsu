use vstd::prelude::*;
#[path = "../src/sync/lock_steps.rs"]
mod lock_steps;
use lock_steps::{exclusive, restore, withdraw};

verus! {
// Count is sampled after acquiring the turnstile. There are no externally
// cloneable Arc handles. Each live reader owns one extra reference.
fn guarded_transfer<T>(data: T, count: usize, Ghost(readers): Ghost<nat>) -> (out: Option<T>)
    requires count == readers + 1,
    ensures out == Some(data),
{
    let mut cell = Some(data);
    if exclusive(count) {
        assert(readers == 0);
        let guard = withdraw(&mut cell).unwrap();
        let other = withdraw(&mut cell);
        assert(other.is_none());
        restore(&mut cell, guard);
    } else {
        assert(readers > 0);
    }
    cell
}
}
fn main() {}
