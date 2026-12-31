// One parked worker, one or more notifications, then a successful take.
// Keep only the AcqRel part of each SeqCst swap. This says nothing about
// the SC order between the token, asleep bits and the event queue.
include!("queue.rs");
#[path = "../../ritsu-core-proto/src/token.rs"]
mod token;

// As in the SC client, each call acts on one observation. Only the swaps
// below are related to a weak history; the mask is not part of the claim.
type Word<'a> = Seat;
type Bits<'a> = Mask;
use Order::SeqCst;
verus! {
enum Order { SeqCst }
struct Seat { value: u8 }
impl Seat {
    fn swap(&mut self, next: u8, _order: Order) -> (out: u8)
        ensures out == old(self).value, final(self).value == next,
    {
        let out = self.value;
        self.value = next;
        out
    }
    fn compare_exchange(&mut self, old_value: u8, next: u8, _success: Order, _failure: Order) -> (r: Result<u8,u8>)
        ensures r is Ok <==> old(self).value == old_value,
            final(self).value == if r is Ok { next } else { old(self).value },
    {
        if self.value == old_value { self.value = next; Ok(old_value) } else { Err(self.value) }
    }
}
#[derive(Clone, Copy)]
struct Mask { value: u64 }
impl Mask {
    fn load(&self, _order: Order) -> (out: u64) ensures out == self.value { self.value }
    fn fetch_or(&mut self, mask: u64, _order: Order) -> (out: u64)
        ensures out == old(self).value, final(self).value == out | mask,
    { let out = self.value; self.value |= mask; out }
    fn fetch_and(&mut self, mask: u64, _order: Order) -> (out: u64)
        ensures out == old(self).value, final(self).value == out & mask,
    { let out = self.value; self.value &= mask; out }
}

// Check an arbitrary publisher, including a coalesced one. The first
// publisher alone owes a ring, but the taker sees every publisher's view.
fn coalesced(mut publisher: Seat, mut taker: Seat,
    Ghost(q): Ghost<Seq<Rmw<u8>>>, Ghost(i): Ghost<int>, Ghost(last): Ghost<int>)
    -> (out: (bool, bool))
    requires chain(q, 0, last), 0 <= i < last, q[0].previous == token::PARKED,
        forall|k:int| 0 <= k < last ==> #[trigger] q[k].next == 2 && q[k].order == Ordering::AcqRel,
        q[last].order == if cfg!(weak_take) { Ordering::Relaxed } else { Ordering::AcqRel },
        q[last].next == token::EMPTY,
        publisher.value == q[i].previous, taker.value == q[last].previous,
    ensures out.0 == (i == 0), out.1, q[last].end.contains(q[i].start),
{
    proof {
        reveal(linked);
        if i > 0 { link(q[i-1], q[i]); }
        link(q[last-1], q[last]);
        if receives(q[last]) { visible(q, i, last); }
    }
    let ring = token::set(&mut publisher);
    let received = token::take(&mut taker);
    assert(publisher.value == q[i].next && taker.value == q[last].next);
    (ring, received)
}
}
