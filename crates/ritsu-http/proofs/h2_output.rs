#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h2/output.rs"]
mod output;
#[path = "../src/h2/slot.rs"]
mod slot;
#[path = "../src/h2/locked.rs"]
mod locked;
use slot::Slot;
use output::*;
fn main() {}

verus! {
// Induction at an arbitrary poll cut. No assumption that either slice
// finished, or that the previous flush reached the previous write.
fn poll<C: Batch, P: Payload, W: Transport>(c: &mut C, p: &mut Option<(P, usize)>, io: &mut W,
    selected: u64, flushed: &mut u64, mut dirty: bool, try_flush: bool) -> bool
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
    if pending(c, p) != 0 {
        match attempt(c, p, io) {
            Err(()) | Ok(Some(0)) => return false,
            Ok(Some(_)) => dirty = true,
            Ok(None) => (),
        }
    }
    !try_flush || !dirty || flush(io, selected, pending(c, p), flushed, &mut dirty).is_ok()
}

// Arbitrary polls after selection. A close can precede publication under
// the lock, even after the driver claimed the byte offset. At the final
// cut force teardown rather than assume a stalled transport makes progress.
fn settle<T, C: Batch, P: Payload, W: Transport>(mut c: C, mut p: Option<(P, usize)>, io: &mut W,
    selected: u64, mut flushed: u64, end: u64, initial: Slot<T>, turns: usize,
    close_at: usize, race: bool) -> (success: bool)
    requires valid(c, p), selected == accepted(*old(io)).len() + remaining(c, p).len(),
        flushed == covered(*old(io)) <= accepted(*old(io)).len(),
        flushed < end <= selected, initial == Slot::Sending || initial == Slot::Closed,
    ensures success ==> end <= covered(*final(io)),
        initial == Slot::Closed ==> !success,
{
    let mut slot = initial;
    let mut receipt = Some(end);
    let mut i = 0;
    while i < turns
        invariant i <= turns, valid(c, p), receipt == Some(end),
            selected == accepted(*io).len() + remaining(c, p).len(),
            flushed == covered(*io) <= accepted(*io).len(),
            slot == initial, slot == Slot::Sending || slot == Slot::Closed,
        decreases turns - i,
    {
        if i == close_at && !race { break; }
        if !poll(&mut c, &mut p, io, selected, &mut flushed, true, true) { break; }
        if locked::take_covered(&mut receipt, flushed) {
            if i == close_at { let _ = slot.close(); }
            slot.flush();
            let again = locked::take_covered(&mut receipt, u64::MAX);
            assert(!again);
            let r = slot.receipt();
            assert(r != Ok(false));
            assert(initial == Slot::Closed ==> r.is_err());
            return r.is_ok();
        }
        if i == close_at { break; }
        i += 1;
    }
    let _ = slot.close();
    slot.flush();
    let r = slot.receipt();
    assert(r.is_err());
    false
}

fn abandon<T>(mut q: [Option<T>; 2], mut slot: Slot<T>, item: T)
    requires locked::packed(q), slot == Slot::Empty,
{
    let r = locked::enqueue(&mut q, &mut slot, item, true);
    assert(r.is_ok());
    let (discarded, _) = locked::close(&mut q, &mut slot);
    assert(discarded == Slot::Ready(item));
    let (again, _) = locked::close(&mut q, &mut slot);
    assert(again == Slot::Closed);
    let next = locked::dequeue(&mut q, &mut slot);
    assert(next.is_none());
    let r = slot.receipt();
    assert(r.is_err());
}
}
