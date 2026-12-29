#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h2/output.rs"]
mod output;
use output::*;
fn main() {}

verus! {
// Induction at an arbitrary poll cut. No assumption that either slice
// finished, or that the previous flush reached the previous write.
fn poll<C: Batch, P: Payload, W: Transport>(c: &mut C, p: &mut Option<(P, usize)>, io: &mut W,
    selected: u64, flushed: &mut u64, mut dirty: bool, try_flush: bool)
    requires valid(*old(c), *old(p)),
        selected == accepted(*old(io)).len() + remaining(*old(c), *old(p)).len(),
        *old(flushed) == covered(*old(io)) <= accepted(*old(io)).len(),
    ensures valid(*final(c), *final(p)),
        accepted(*old(io)).is_prefix_of(accepted(*final(io))),
        accepted(*final(io)) + remaining(*final(c), *final(p)) == accepted(*old(io)) + remaining(*old(c), *old(p)),
        selected == accepted(*final(io)).len() + remaining(*final(c), *final(p)).len(),
        *final(flushed) == covered(*final(io)),
        *old(flushed) <= *final(flushed) <= accepted(*final(io)).len(),
        *final(flushed) > *old(flushed) ==> try_flush && *final(flushed) == accepted(*final(io)).len(),
{
    let result = attempt(c, p, io);
    if try_flush && result.is_ok() {
        let _ = flush(io, selected, pending(c, p), flushed, &mut dirty);
    }
}
}
