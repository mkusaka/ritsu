use vstd::prelude::*;
#[path = "../src/primitives/version_steps.rs"]
mod version_steps;
use version_steps::{advance, observe};

verus! {
// A pending check may be abandoned. After one or two notifications,
// closing drains the latest revision once, even at exhaustion.
fn coalesce_then_close(start:u64) -> (out:u64)
    requires start < u64::MAX,
    ensures out > start, out <= start + 2,
{
    let mut seen = start;
    let pending = observe(start, false, &mut seen);
    assert(pending.is_none() && seen == start);
    let (first, sealed, accepted) = advance(start, false);
    assert(accepted);
    let (latest, _, _) = advance(first, sealed);
    let (same, closed, late) = advance(latest, true);
    assert(!late && same == latest && closed);
    let result = observe(same, closed, &mut seen).unwrap().unwrap();
    let end = observe(same, closed, &mut seen).unwrap();
    assert(end.is_none());
    result
}
}
fn main() {}
