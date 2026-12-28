use vstd::prelude::*;
#[path = "../src/sync/lock_steps.rs"]
mod lock_steps;
use lock_steps::{restore, withdraw};

verus! {
// The slot is empty while a guard has the payload, so nobody else can take it.
fn guarded_transfer<T>(data: T) -> (out: Option<T>)
    ensures out == Some(data),
{
    let mut cell = Some(data);
    let guard = withdraw(&mut cell).unwrap();
    let other = withdraw(&mut cell);
    assert(other.is_none());
    restore(&mut cell, guard);
    cell
}
}
fn main() {}
