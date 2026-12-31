//! Induction over finite prefixes. Runtime glue is checked by scripts/duty-proof.py.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/runtime/arming.rs"]
mod arming;
use arming::{Cadence, CONFIRM_US, FAST_MS, HEAD_US, SLOW_MS};
fn main() {}

verus! {
enum Event {
    Look(bool, bool), // confirmed find, retry (both may be true)
    Rest(u8),       // elapsed milliseconds, rounded down and capped
}

spec fn credit(c: &Cadence) -> int {
    9000 * (c.left as int + if c.confirming { 1int } else { 0int })
        + 2000 * c.saved as int
}

spec fn valid(c: &Cadence) -> bool {
    c.held_us == CONFIRM_US || c.held_us == HEAD_US || c.held_us == 1000
}

// A slow look pays for itself and one confirmation; a fast look spends
// either a hold unit or a confirmation. Advancing a held look costs at most 2000 more.
fn look(c: &mut Cadence, found: bool, retry: bool, hold: u8) -> (us: u64)
    requires valid(old(c)),
    ensures
        valid(final(c)),
        11000 + credit(final(c)) <= 2 * us + credit(old(c)) + if found { 9000 * hold as int } else { 0 },
        !found ==> final(c).left <= old(c).left,
        !found && old(c).left > 0 ==> final(c).left < old(c).left,
{
    let due = c.micros();
    c.sampled(found, retry, hold);
    assert(FAST_MS == 1 && SLOW_MS == 10);
    due
}

fn rest(c: &mut Cadence, elapsed: u8)
    ensures credit(final(c)) <= 2000 * elapsed as int + credit(old(c)), valid(final(c)),
        final(c).left <= old(c).left,
{
    c.after_rest(elapsed);
    assert(FAST_MS == 1 && SLOW_MS == 10);
}

spec fn count(e: Event) -> int { if e is Look { 1 } else { 0 } }
spec fn find(e: Event) -> int { if e matches Event::Look(true, _) { 1 } else { 0 } }

spec fn looks(events: Seq<Event>) -> int decreases events.len() {
    if events.len() == 0 { 0 } else { looks(events.drop_last()) + count(events.last()) }
}

spec fn finds(events: Seq<Event>) -> int decreases events.len() {
    if events.len() == 0 { 0 } else { finds(events.drop_last()) + find(events.last()) }
}

// `time` sums the minimum waits and the distinct, rounded-down rest gaps.
// Any larger virtual time T also bounds this prefix (including an unfinished wait).
fn prefix(events: &[Event], hold: u8) -> (time: Ghost<int>)
    ensures 11000 * looks(events@) <= 2 * time@ + 9000 * hold as int * finds(events@) + 9000,
{
    let mut c = Cadence::new(true);
    let ghost mut time = 0int;
    let mut i = 0;
    while i < events.len()
        invariant
            i <= events.len(),
            valid(&c),
            11000 * looks(events@.take(i as int)) + credit(&c)
                <= 2 * time + 9000 * hold as int * finds(events@.take(i as int)) + 9000,
        decreases events.len() - i,
    {
        let ghost e = events@[i as int];
        let ghost previous = time;
        let ghost saved = credit(&c);
        match &events[i] {
            Event::Look(found, retry) => {
                let us = look(&mut c, *found, *retry, hold);
                proof { time = time + us; }
            },
            Event::Rest(ms) => {
                rest(&mut c, *ms);
                proof { time = time + 1000 * *ms; }
            },
        }
        proof {
            assert(11000 * count(e) + credit(&c) <= 2 * (time - previous) + saved + 9000 * hold as int * find(e));
            let p = events@.take(i as int);
            let q = events@.take(i + 1);
            assert(q.drop_last() =~= p);
            assert(q.last() == e);
            assert(q.len() > 0);
            assert(looks(q) == looks(p) + count(e));
            assert(finds(q) == finds(p) + find(e));
            assert(9000 * hold as int * finds(q)
                == 9000 * hold as int * finds(p) + 9000 * hold as int * find(e)) by (nonlinear_arith)
                requires finds(q) == finds(p) + find(e);
            assert(11000 * looks(q) + credit(&c) <= 2 * time + 9000 * hold as int * finds(q) + 9000);
        }
        i += 1;
    }
    assert(events@.take(i as int) =~= events@);
    Ghost(time)
}
}
