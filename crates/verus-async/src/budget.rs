//! Cooperative work accounting. The boolean means that the caller must
//! arrange a future poll and return Pending without starting the operation.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Charge one unit. Returns the remaining budget and whether to yield.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.1 == (remaining == 0),
        out.1 ==> out.0 == 0,
        !out.1 ==> out.0 + 1 == remaining,
))]
pub fn charge(remaining: u32) -> (u32, bool) {
    if remaining == 0 {
        (0, true)
    } else {
        (remaining - 1, false)
    }
}
