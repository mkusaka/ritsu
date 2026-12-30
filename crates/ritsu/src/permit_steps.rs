//! Return one permit either to the pool or directly to a waiter.
#[cfg(verus_only)]
use vstd::prelude::*;

/// A handoff reserves the returned unit without changing free capacity.
#[cfg_attr(verus_only, verus_spec(out =>
    requires has_waiter || free < usize::MAX,
    ensures
        out.1 == has_waiter,
        out.0 == if has_waiter { free as int } else { free + 1 },
        out.0 as int + (if out.1 { 1int } else { 0int }) == free as int + 1,
))]
#[cfg_attr(kani, kani::requires(has_waiter || free < usize::MAX))]
#[cfg_attr(kani, kani::ensures(|out: &(usize, bool)|
    out.1 == has_waiter && out.0 as u128 + u128::from(out.1) == free as u128 + 1
))]
pub(super) fn release_credit(free: usize, has_waiter: bool) -> (usize, bool) {
    if has_waiter {
        (free, true)
    } else {
        (free + 1, false)
    }
}
