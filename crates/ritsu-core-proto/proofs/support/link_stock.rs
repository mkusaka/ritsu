//! Project the native stock loop onto an arbitrary sequence of CAS predecessors.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "crates/ritsu-core-proto/src/room/stock_word.rs"]
mod stock_word;
use stock_word::{cache_credit, UNITS};
fn main() {}

verus! {
enum Order { Acquire, AcqRel, SeqCst }
use Order::{Acquire, AcqRel, SeqCst};

// The original guarded-credit proof allows the load and CAS to see different words.
struct Location { sample: u64, value: u64 }
type StockWord<'a> = Location;
impl Location {
    fn load(&self, _: Order) -> (out: u64) ensures out == self.sample { self.sample }
    fn compare_exchange(&mut self, seen: u64, next: u64, _: Order, _: Order) -> (out: Result<u64,u64>)
        ensures if seen == old(self).value { out == Ok(seen) && final(self).value == next }
                else { out == Err(old(self).value) && final(self).value == old(self).value },
    {
        if seen == self.value { self.value = next; Ok(seen) } else { Err(self.value) }
    }
}

struct Attempt { expected: u64, proposed: u64, before: u64 }
impl Attempt {
    spec fn wins(self) -> bool { self.expected == self.before }
}
struct Word { sample: u64, value: u64, predecessors: Vec<u64>, calls: Vec<Attempt> }
impl Word {
    fn load(&self, _: Order) -> (out: u64) ensures out == self.sample { self.sample }
    fn compare_exchange(&mut self, expected: u64, proposed: u64, _: Order, _: Order) -> (out: Result<u64,u64>)
        ensures final(self).sample == old(self).sample,
            final(self).calls@.drop_last() == old(self).calls@,
            final(self).calls@.len() == old(self).calls@.len() + 1,
            ({ let a = final(self).calls@.last();
                &&& a.expected == expected && a.proposed == proposed
                &&& final(self).value == if a.wins() { proposed } else { a.before }
                &&& out == if a.wins() { Ok(a.before) } else { Err(a.before) }
            }),
    {
        // An arbitrary intervening modification can supply this predecessor.
        let before = self.predecessors.pop().unwrap_or(self.value);
        self.calls.push(Attempt { expected, proposed, before });
        if before == expected { self.value = proposed; Ok(before) }
        else { self.value = before; Err(before) }
    }
}

struct Part(Word);

proof fn low_range(word: u64) ensures (word & UNITS) <= UNITS {
    assert((word & 0x7fff_ffffu64) <= 0x7fff_ffffu64) by(bit_vector);
}

spec fn next_input(sample: u64, calls: Seq<Attempt>) -> u64 {
    if calls.len() == 0 { sample } else { calls.last().before }
}

spec fn chained(sample: u64, calls: Seq<Attempt>) -> bool {
    forall|i: int| 0 <= i < calls.len() ==> #[trigger] calls[i].expected
        == next_input(sample, calls.take(i))
}

#[verifier::prophetic]
spec fn attempts(next: impl Fn(u64) -> Option<u64>, calls: Seq<Attempt>) -> bool {
    forall|i: int| 0 <= i < calls.len() ==> (#[trigger] next.ensures((calls[i].expected,), Some(calls[i].proposed)))
}

proof fn appended(sample: u64, calls: Seq<Attempt>, a: Attempt, next: impl Fn(u64) -> Option<u64>)
    requires chained(sample,calls), attempts(next,calls), a.expected == next_input(sample,calls),
        next.ensures((a.expected,),Some(a.proposed)),
    ensures chained(sample,calls.push(a)), attempts(next,calls.push(a)),
{
    assert forall|i: int| 0 <= i < calls.push(a).len() implies #[trigger] calls.push(a)[i].expected
        == next_input(sample,calls.push(a).take(i)) by {
        if i < calls.len() { assert(calls.push(a).take(i) =~= calls.take(i)); }
        else { assert(calls.push(a).take(i) =~= calls); }
    }
}

impl Part {
    #[verifier::exec_allows_no_decreases_clause]
    fn change(&mut self, next: impl Fn(u64) -> Option<u64>) -> (before: u64)
        requires old(self).0.calls@.len() == 0, forall|value: u64| next.requires((value,)),
        ensures chained(old(self).0.sample, final(self).0.calls@), attempts(next,final(self).0.calls@),
            forall|i: int| 0 <= i + 1 < final(self).0.calls@.len() && 0 <= i ==> !(#[trigger] final(self).0.calls@[i]).wins(),
            ({ let calls = final(self).0.calls@;
                before == next_input(old(self).0.sample, calls)
                && if calls.len() > 0 && calls.last().wins() {
                    final(self).0.value == calls.last().proposed
                    && next.ensures((before,),Some(calls.last().proposed))
                } else { next.ensures((before,),None) }
            }),
    /* CHANGE */

    fn take(&mut self) -> (out: bool)
        requires old(self).0.calls@.len() == 0,
        ensures ({ let calls = final(self).0.calls@;
            out == (calls.len() > 0 && calls.last().wins()) &&
            (out ==> final(self).0.value & UNITS == (calls.last().before & UNITS) - 1)
        }),
    /* TAKE */

    fn clear(&mut self, stopped: bool) -> (out: usize)
        requires old(self).0.calls@.len() == 0,
        ensures ({ let calls = final(self).0.calls@;
            calls.len() > 0 && calls.last().wins() && out == calls.last().before & UNITS
                && final(self).0.value & UNITS == 0
        }),
    /* CLEAR */
}

// Model one guarded fallback cut; `served` records its explicit credit.
struct CachePart(Location);
impl CachePart {
    fn clear(&mut self, stopped: bool) -> (units: usize)
        ensures units == old(self).0.value & UNITS, units <= UNITS, final(self).0.value & UNITS == 0,
    {
        let before = self.0.value;
        self.0.value = stock_word::clear(before, stopped);
        proof { low_range(before); }
        (before & UNITS) as usize
    }
}
struct Stock { parts: Vec<CachePart>, batch: usize }
struct Room { stock: Stock, stopped: bool }
struct Later { served: Option<(usize,usize)> }
impl Later {
    fn default() -> (out: Self) ensures out.served.is_none() { Self { served: None } }
}
impl Room {
    fn is_stopped(&self, state: &bool) -> (out: bool) ensures out == *state { *state }
    fn serve(&self, part: usize, _: bool, units: usize) -> (out: Later)
        ensures out.served == Some((part, units)),
    { Later { served: Some((part,units)) } }

    fn settle(&mut self, part: usize) -> (out: Later)
        requires part < old(self).stock.parts.len(),
        ensures final(self).stock.parts@.len() == old(self).stock.parts@.len(),
            forall|i: int| 0 <= i < old(self).stock.parts@.len() && i != part ==>
                #[trigger] final(self).stock.parts@[i] == old(self).stock.parts@[i],
            final(self).stock.parts@[part as int].0.value & UNITS == 0,
            out.served == Some((part, ((old(self).stock.parts@[part as int].0.value & UNITS) + 1) as usize)),
    /* SETTLE */

    fn give_back_at(&mut self, part: usize) -> (out: Later)
        requires part < old(self).stock.parts.len(), old(self).stock.batch <= u64::MAX / 2,
        ensures final(self).stock.parts@.len() == old(self).stock.parts@.len(),
            forall|i: int| 0 <= i < old(self).stock.parts@.len() && i != part ==>
                #[trigger] final(self).stock.parts@[i] == old(self).stock.parts@[i],
            ({ let before = old(self).stock.parts@[part as int].0.value & UNITS;
                let after = final(self).stock.parts@[part as int].0.value & UNITS;
                if out.served.is_none() { after == before + 1 }
                else { after == 0 && out.served == Some((part,(before + 1) as usize)) }
            }),
    /* REFUND */
}

struct AtomicBool(bool);
impl AtomicBool {
    fn load(&self, _: Order) -> (b: bool) ensures b == self.0 { self.0 }
}
struct Seat { in_queue: AtomicBool }
impl Seat {
    fn at(seats: &[Self], worker: usize) -> (out: &Self)
        requires worker < seats.len(), ensures *out == seats@[worker as int],
    /* SEAT */
}
struct Ring { worker: usize }
struct RingAt { worker: usize, in_queue: bool }
type Bed<'a> = &'a AtomicBool;
mod sleep {
    use super::*;
    pub(super) fn find(bed: Bed<'_>, ring: Ring) -> (out: RingAt)
        ensures out.worker == ring.worker, out.in_queue == bed.0,
    /* BED */
}
struct Marks { seats: Vec<Seat> }
impl Marks {
    fn find(&self, ring: Ring) -> (out: RingAt)
        requires ring.worker < self.seats.len(),
        ensures out.worker == ring.worker, out.in_queue == self.seats@[ring.worker as int].in_queue.0,
    /* ROUTE */
}
}
