//! The shared runtime's real busy and post-nap call sites.
#[path = "crates/ritsu-core-proto/src/runtime/patrol.rs"]
mod patrol;
use vstd::prelude::*;
type Instant = u64;
fn main() {}

verus! {

const READ_CLOCK: u32 = /* READ_CLOCK */;

fn busy(owned: bool, used: bool, turn: u32, now: Instant, due: Instant) -> (out: bool)
    ensures out == (!owned && (used || turn % 32 == 0) && now >= due),
{
    let mut attempt = false;
    /* BUSY */
    attempt
}

// None leaves the deadline intact; Some is the idle argument at the call.
fn nap(owned: bool, adaptive: bool, now: Instant, due: Instant) -> (out: (Option<bool>, Instant))
    ensures out.0 == if !owned && now >= due { Some(!adaptive) } else { None },
        out.0 is None ==> out.1 == due,
{
    #[allow(unused_mut)]
    let mut deadline = due;
    let mut called = None;
    /* NAP */
    (called, deadline)
}

}
