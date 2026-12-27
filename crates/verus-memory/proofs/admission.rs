use vstd::prelude::*;
include!("../src/admission_steps.rs");

verus! {
// Pending movable indices are ordered oldest to newest. The owner's
// pop removes the first, the thief the last. The last remaining node
// may still contain a stale edge. Its value is never used on removal.
fn project(remaining:usize, newest:usize, removed:usize, older:usize,
           Ghost(pending): Ghost<Seq<usize>>) -> (out:usize)
    requires
        pending.len() == remaining + 1,
        pending.last() == newest,
        removed == pending.first() || removed == newest,
        remaining > 0 ==> pending.first() != newest,
        remaining > 0 && removed == newest ==> older == pending[pending.len()-2],
    ensures
        remaining == 0 ==> out == usize::MAX,
        remaining > 0 && removed == pending.first() ==> out == pending.drop_first().last(),
        remaining > 0 && removed == newest ==> out == pending.drop_last().last(),
{
    after_removal(remaining,newest,removed,older)
}
}
fn main() {}
