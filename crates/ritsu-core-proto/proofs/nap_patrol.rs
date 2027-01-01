//! A due nap enters patrol. For one helper and one fixed, awake peer,
//! at most two eligible observations ask to take the peer's waiting work.
#[path = "../src/runtime/patrol.rs"]
mod patrol;
use vstd::prelude::*;
// The production cut uses only order, not platform clock arithmetic.
type Instant = u64;
fn main() {}

verus! {
// The loop's true arm calls patrol. A false arm does not write the deadline.
fn nap_cut<T>(owned: bool, now: u64, due: u64, look: impl FnOnce() -> T) -> (result: Option<T>)
    requires !owned && now >= due ==> look.requires(()),
    ensures result.is_some() == (!owned && now >= due),
        result is Some ==> look.ensures((), result.unwrap()),
{
    if !owned && patrol::after_nap(now, due) { Some(look()) } else { None }
}

fn eligible_twice(previous: Option<u32>, turn: u32) -> (looks: u8)
    ensures 1 <= looks <= 2, looks == 1 <==> previous == Some(turn),
{
    let mut seen = previous;
    if patrol::note_turn(&mut seen, turn) { return 1; }
    let stuck = patrol::note_turn(&mut seen, turn);
    assert(stuck);
    2
}
}
