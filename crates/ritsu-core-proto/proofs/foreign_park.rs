//! Remember a wake until the owner consumes it, regardless of false returns.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../../ritsu/src/core/park_token.rs"]
mod park_token;
#[path = "../../verus-async/proofs/shared/work.rs"]
mod work;
use work::{Event, Meter};
fn main() {}

verus! {
// One armed check per park invocation; each condvar return authorizes one
// more check. True consumes the token and ends the invocation, false waits.
// The grant counts *every* condvar return, including spurious returns.
spec fn meter() -> Meter<bool, bool> {
    Meter {
        per_find: 1, per_tick: 0, burst: 1,
        left: |can_check: bool| if can_check { 1nat } else { 0nat },
        work: |_s: bool, returned: bool| if returned { 0nat } else { 1nat },
        event: |_s: bool, returned: bool| if returned { Event::Find } else { Event::Other },
    }
}

fn check(woken: &mut bool) -> (done: bool)
    ensures done == *old(woken), !*final(woken), meter().step(true, false, false),
{
    park_token::consume_wake(woken)
}

proof fn after_wait()
    ensures meter().step(false, true, true),
{}

fn coalesce(woken: &mut bool) -> (ring: bool)
    ensures *final(woken), ring == !*old(woken),
{
    let first = park_token::offer_wake(woken);
    let again = park_token::offer_wake(woken);
    assert(!again);
    first
}

proof fn prefix_bound(states: Seq<bool>, returns: Seq<bool>, n: nat)
    requires states.len() == returns.len() + 1, n <= returns.len(),
        forall|i: int| 0 <= i < n ==> if #[trigger] returns[i] {
            !states[i] && states[i+1]
        } else {
            states[i] && !states[i+1]
        },
    ensures meter().total(states, returns, n).work <= meter().total(states, returns, n).finds + 1,
{
    assert forall|i: int| 0 <= i < n implies meter().step(states[i], #[trigger] returns[i], states[i+1]) by {}
    meter().bound(states, returns, n);
}
}
