#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/stream/send_slot.rs"]
mod send_slot;
use send_slot::*;
fn main() {}

verus! {
// A miss at probe is a stutter. The retry can be arbitrarily late, even
// after the other side has returned and borrowed the sender again.
enum Action<W> { Probe, Retry(W), Failure, Return, Cancel }

spec fn one<S,W>(slot: SendSlot<S,(bool,W)>, rx: Option<S>, tx: Option<S>, sender: S) -> bool {
    &&& clean(slot)
    &&& (slot.available.is_some() as int) + (rx.is_some() as int) + (tx.is_some() as int) == 1
    &&& slot.available.is_some() ==> slot.available == Some(sender)
    &&& rx.is_some() ==> rx == Some(sender)
    &&& tx.is_some() ==> tx == Some(sender)
    &&& slot.waiting.is_some() ==> (slot.waiting.unwrap().0 == tx.is_some())
}

fn interleave<S: SendState,W>(sender: S, mut trace: Vec<(bool,Action<W>)>) {
    let mut slot = SendSlot::<S,(bool,W)>::new(sender);
    let mut rx = None;
    let mut tx = None;
    let ghost mut registered = 0int;
    let ghost mut retired = 0int;
    let ghost mut wakes = 0int;
    let ghost mut failures = 0int;
    let ghost mut broadcasts = 0int;
    while trace.len() != 0
        invariant one(slot,rx,tx,sender),
            registered == retired + wakes + (slot.waiting.is_some() as int),
            failures == broadcasts + (slot.notify as int),
        decreases trace.len(),
    {
        let (reader, action) = trace.pop().unwrap();
        let held = if reader { &mut rx } else { &mut tx };
        let ghost before = slot;
        match action {
            Action::Probe => if held.is_none() {
                *held = slot.probe();
                assert(slot.waiting == before.waiting);
            },
            Action::Retry(w) => if held.is_none() {
                let (loan, unused) = slot.claim_or_wait((reader,w));
                *held = loan;
                if held.is_none() {
                    assert(slot.waiting == Some((reader,w)));
                    assert(unused == before.waiting);
                    proof {
                        registered = registered + 1;
                        retired = retired + (unused.is_some() as int);
                    }
                } else {
                    assert(unused == Some((reader,w)));
                }
            },
            Action::Failure => {
                let request = slot.fail();
                assert(request.is_some() == before.available.is_some());
                assert(request.is_some() ==> request == Some(listeners(sender)));
                proof {
                    // Repeated reports of the same sticky failure coalesce.
                    failures = failures + (!before.notify as int);
                    broadcasts = broadcasts + (request.is_some() as int);
                }
            },
            Action::Return | Action::Cancel => if held.is_some() {
                let (waiter, request) = slot.restore(held);
                assert(slot.available == Some(sender) && held.is_none());
                assert(waiter == before.waiting);
                assert(waiter.is_some() ==> waiter.unwrap().0 != reader);
                assert(request == if before.notify { Some(listeners(sender)) } else { None });
                proof {
                    wakes = wakes + (waiter.is_some() as int);
                    broadcasts = broadcasts + (request.is_some() as int);
                }
            },
        }
    }
    // No loan survives the last poll, including a cancelled operation.
    if rx.is_some() {
        let (w,n) = slot.restore(&mut rx);
        proof { wakes = wakes + (w.is_some() as int); broadcasts = broadcasts + (n.is_some() as int); }
    } else if tx.is_some() {
        let (w,n) = slot.restore(&mut tx);
        proof { wakes = wakes + (w.is_some() as int); broadcasts = broadcasts + (n.is_some() as int); }
    }
    assert(slot.available == Some(sender) && rx.is_none() && tx.is_none());
    assert(failures == broadcasts && registered == retired + wakes);
    if slot.extractable() {
        let original = slot.extract();
        assert(original == sender && idle(original));
    } else {
        assert(!idle(sender));
    }
}
}
