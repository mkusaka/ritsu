#[path = "../src/upload_steps.rs"]
mod steps;
use std::{collections::VecDeque, sync::Arc};
use vstd::prelude::*;
fn main() {}

verus! {
// Induction step for the first piece, including a coalesced body suffix.
fn write(queue: &mut VecDeque<Arc<Vec<u8>>>, sent: &mut usize, head: Ghost<Seq<u8>>,
    body: Ghost<Seq<u8>>, wire: Ghost<Seq<u8>>, count: usize) -> (next: Ghost<Seq<u8>>)
    requires old(queue)@.len() > 0, old(queue)@[0]@ == head@ + body@,
        wire@ == (head@ + body@).take(*old(sent) as int),
        0 < count <= old(queue)@[0].len() - *old(sent),
    ensures next@ == (head@ + body@).take(*old(sent) + count),
        next@.take(if next@.len() < head@.len() { next@.len() as int } else { head@.len() as int })
            == head@.take(if next@.len() < head@.len() { next@.len() as int } else { head@.len() as int }),
        if final(queue)@ == old(queue)@ {
            *final(sent) == next@.len() < (head@ + body@).len()
        } else { next@ == head@ + body@ && *final(sent) == 0 && final(queue)@ == old(queue)@.skip(1) },
{
    let piece = steps::front(queue).unwrap();
    let offered = steps::offer(piece.as_slice(), *sent);
    let ghost bytes = wire@ + offered@.take(count as int);
    let ok = steps::accept(queue, sent, count);
    assert(ok);
    assert(bytes =~= (head@ + body@).take(*old(sent) + count));
    let ghost n = if bytes.len() < head@.len() { bytes.len() as int } else { head@.len() as int };
    assert(bytes.take(n) =~= head@.take(n));
    proof {
        if bytes.len() == (head@ + body@).len() {
            assert(bytes =~= head@ + body@);
            assert(queue@.len() + 1 == old(queue)@.len());
        }
    }
    Ghost(bytes)
}

// Stop at the first completed piece or the end of the accepted counts.
fn history(head: Vec<u8>, body: Option<Arc<Vec<u8>>>, counts: &[usize]) -> (out: Ghost<Seq<u8>>)
    requires head.len() > 0,
        forall|i:int| 0 <= i < counts.len() ==> counts@[i] > 0,
    ensures out@.len() >= head.len() ==> out@.take(head.len() as int) == head@,
        out@.len() < head.len() ==> out@ == head@.take(out@.len() as int),
{
    let mut queue = VecDeque::new();
    steps::start(&mut queue, head, body);
    let ghost suffix = if body.is_some() && body.unwrap().len() <= steps::COALESCE {
        body.unwrap()@
    } else { Seq::<u8>::empty() };
    let ghost piece = head@ + suffix;
    assert(queue@[0]@ =~= piece);
    let mut sent = 0;
    let mut i = 0;
    let mut wire = Ghost(Seq::<u8>::empty());
    assert(wire@ =~= piece.take(0));
    while i < counts.len()
        invariant piece == head@ + suffix, queue@.len() > 0, queue@[0]@ == piece, sent < piece.len(),
            wire@ == piece.take(sent as int), i <= counts.len(),
            forall|k:int| 0 <= k < counts.len() ==> counts@[k] > 0,
        decreases counts.len() - i,
    {
        let count = counts[i];
        if count > queue[0].len() - sent { break; }
        wire = write(&mut queue, &mut sent, Ghost(head@), Ghost(suffix), wire, count);
        if sent == 0 {
            assert(wire@.take(head.len() as int) =~= head@);
            return wire;
        }
        i += 1;
    }
    proof {
        if sent >= head.len() { assert(wire@.take(head.len() as int) =~= head@); }
        else { assert(wire@ =~= head@.take(wire@.len() as int)); }
    }
    wire
}
}
