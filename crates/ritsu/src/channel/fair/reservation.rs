//! Reservation tests shared by the ready preview and the retry path.
//! The lock owner supplies the sizes of the whole set and its prefix.
use std::collections::BTreeSet;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::btree_set_wf};

#[cfg_attr(verus_only, verus_spec(
    requires btree_set_wf(old(due)),
    ensures btree_set_wf(final(due)), final(due)@ == old(due)@.insert(id),
))]
pub(super) fn mark(due: &mut BTreeSet<u128>, id: u128) {
    due.insert(id);
}

#[cfg_attr(verus_only, verus_spec(
    requires btree_set_wf(old(due)),
    ensures btree_set_wf(final(due)), final(due)@ == old(due)@.remove(id),
))]
pub(super) fn release(due: &mut BTreeSet<u128>, id: u128) {
    due.remove(&id);
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures
    available > reserved ==> out == available - reserved,
    available <= reserved ==> out == 0,
    out > 0 <==> available > reserved,
))]
pub(super) fn unreserved(available: usize, reserved: usize) -> usize {
    available.saturating_sub(reserved)
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures out == (available > older)))]
pub(super) fn admits(available: usize, older: usize) -> bool {
    available > older
}
