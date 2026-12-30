#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/stream/transfer_slot.rs"]
mod transfer_slot;
use transfer_slot::*;
fn main() {}

verus! {
// A new caller inherits the same obligation after any number of pending polls.
proof fn cancellation<F>(start:F, cut:F, next:F)
    requires valid(start), retained(start, cut), retained(cut, next),
    ensures retained(start, next),
        wire(next) == wire(start) + batch(start).subrange(cursor(start), cursor(next)),
{
    let part = batch(start).subrange(cursor(start), cursor(next));
    let tail = batch(start).skip(cursor(next));
    assert(batch(start).skip(cursor(start)) =~= part + tail);
    assert(wire(next) + tail == (wire(start) + part) + tail);
    let full = wire(next) + tail;
    assert(wire(next).len() == (wire(start) + part).len());
    assert(full.take(wire(next).len() as int) =~= wire(next));
    assert(full.take((wire(start) + part).len() as int) =~= wire(start) + part);
}
}
