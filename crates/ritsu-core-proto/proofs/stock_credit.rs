//! Check the guarded credit against an arbitrarily changed CAS word.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../../ritsu/src/core/room/stock_word.rs"]
mod stock_word;
#[path = "../../verus-async/proofs/shared/work.rs"]
mod work;
use work::{Event, Meter};
fn main() {}

verus! {
enum Order { Acquire, AcqRel }
use Order::{Acquire, AcqRel};

// The observation and the later RMW can see different words. Native
// ordering and the behavior of strong CAS are the adapter boundary.
struct Location { sample: u64, value: u64 }
type StockWord<'a> = Location;
impl Location {
    fn load(&self, _: Order) -> (seen: u64)
        ensures seen == self.sample,
    { self.sample }

    fn compare_exchange(&mut self, seen: u64, next: u64, _: Order, _: Order) -> (r: Result<u64, u64>)
        ensures if seen == old(self).value {
            r == Ok(seen) && final(self).value == next
        } else {
            r == Err(old(self).value) && final(self).value == old(self).value
        },
    {
        if seen == self.value {
            self.value = next;
            Ok(seen)
        } else {
            Err(self.value)
        }
    }
}

proof fn restart_and_look(w: u64)
    ensures (w & stock_word::RESTART) >> 32 == w >> 32,
        (w & stock_word::RESTART) & stock_word::UNITS == w & stock_word::UNITS,
        (w & stock_word::RESTART) & stock_word::STOPPED == 0,
        w | 0 == w,
{
    assert((w & !0x8000_0000u64) >> 32 == w >> 32
        && (w & !0x8000_0000u64) & 0x7fff_ffff == w & 0x7fff_ffff
        && (w & !0x8000_0000u64) & 0x8000_0000 == 0 && w | 0 == w) by(bit_vector);
}

// Any failed cache credit must be returned to the room. In particular the
// two callers may observe the same spare capacity but cannot both use it.
fn credit_or_keep(word: &mut Location, credit: u64, limit: Option<u64>) -> (uncached: u64)
    ensures (final(word).value & stock_word::UNITS) + uncached == (old(word).value & stock_word::UNITS) + credit,
{
    if stock_word::cache_credit(word, credit, limit) { 0 } else { credit }
}

fn full_word(word: &mut Location, credit: u64, limit: Option<u64>) -> (cached: bool)
    requires old(word).value & stock_word::UNITS == stock_word::UNITS, credit > 0,
    ensures !cached, final(word).value == old(word).value,
{
    stock_word::cache_credit(word, credit, limit)
}

// The room's native loops project to these cuts. The source check pins the
// comparisons, progress branches and queue updates in room.rs.
spec fn meter(burst: nat) -> Meter<nat, (bool, bool)> {
    Meter { per_find: 1, per_tick: 0, burst,
        left: |left: nat| left,
        work: |_left: nat, e: (bool, bool)| if e.0 { 1nat } else { 0nat },
        event: |_left: nat, e: (bool, bool)| if e.1 { Event::Find } else { Event::Other },
    }
}

// One CAS may finish. Only a failed strong CAS that observed a different
// word pays for a retry. Given a stable word, the next attempt finishes.
proof fn change_step(seen: u64, now: u64, retry: bool)
    requires retry ==> seen != now,
    ensures meter(1).step(1, (true, retry), if retry { 1nat } else { 0nat }),
{}

// A scan can collect units, or get one initial all-empty sample for free.
// Another incomplete scan must observe nonempty stock or a changed empty
// sample. In quiescence the next equal empty sample ends the search.
proof fn scan_step(first: bool, found: bool, empty: bool, same: bool)
    requires first ==> !same,
    ensures ({
        let done = found || empty && same;
        let initial = first && empty && !found;
        let changed = !done && !initial;
        meter(2).step(if first { 2nat } else { 1nat }, (true, changed),
            if done { 0nat } else if initial { 1nat } else if first { 2nat } else { 1nat })
    }),
{}

// Each successful collect reduces the remaining deficit, and a zero result
// ends the loop rather than spending another collect on the same deficit.
proof fn take_step(deficit: nat, collected: nat)
    requires deficit > 0,
    ensures meter(deficit).step(deficit, (true, false),
        if collected == 0 || collected >= deficit { 0nat } else { (deficit-collected) as nat }),
{}

// Pending callbacks are produced by actual grants and removed by the pop.
// A finite number of grants and terminating calls suffice to drain the list.
proof fn refund_steps(pending: nat)
    ensures meter(1).step(pending, (false, true), pending+1),
        pending > 0 ==> meter(1).step(pending, (true, false), (pending-1) as nat),
{}

proof fn prefix_bound(burst: nat, states: Seq<nat>, events: Seq<(bool, bool)>, n: nat)
    requires states.len() == events.len()+1, n <= events.len(), states[0] <= burst,
        forall|i: int| 0 <= i < n ==> meter(burst).step(states[i], #[trigger] events[i], states[i+1]),
    ensures meter(burst).total(states, events, n).work + states[n as int]
        <= burst + meter(burst).total(states, events, n).finds,
{
    meter(burst).bound(states, events, n);
}
}
