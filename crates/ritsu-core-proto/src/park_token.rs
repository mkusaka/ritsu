//! Token changes under the foreign-thread parker's mutex.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(ring =>
    ensures ring == !*old(woken), *final(woken),
    opens_invariants none
    no_unwind
))]
pub(super) fn offer_wake(woken: &mut bool) -> bool {
    let was = *woken;
    *woken = true;
    !was
}

#[cfg_attr(verus_only, verus_spec(ready =>
    ensures ready == *old(woken), !*final(woken),
    opens_invariants none
    no_unwind
))]
pub(super) fn consume_wake(woken: &mut bool) -> bool {
    let was = *woken;
    *woken = false;
    was
}
