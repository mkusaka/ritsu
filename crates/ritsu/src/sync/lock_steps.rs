//! Exclusive payload transfer under a mutex or reader drain gate.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Empty the slot before granting access.
#[cfg_attr(verus_only, verus_spec(out => ensures *final(slot) == None::<T>, out == *old(slot)))]
pub(super) fn withdraw<T>(slot: &mut Option<T>) -> Option<T> {
    slot.take()
}

/// The guard must return its payload before another owner can acquire.
#[cfg_attr(verus_only, verus_spec(
    requires old(slot).is_none(),
    ensures *final(slot) == Some(value),
))]
pub(super) fn restore<T>(slot: &mut Option<T>, value: T) {
    *slot = Some(value);
}

/// The base reference is included in the count, even while a writer owns it.
#[cfg_attr(verus_only, verus_spec(out => ensures out <==> 1 == references))]
pub(super) fn exclusive(references: usize) -> bool {
    references == 1
}
