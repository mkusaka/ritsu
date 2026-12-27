//! A live ticket missing from the map has already been selected.
use super::forward;
#[cfg(verus_only)]
use super::fresh;
use super::wait_steps::{book, withdraw};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// Register a fresh waiter without replacing an existing ticket.
#[cfg_attr(verus_only, verus_spec(
    requires
        btree_map_wf(old(queue)), fresh(old(queue)@, *old(next)),
        *old(next) < u128::MAX, old(ticket).is_none(),
    ensures
        btree_map_wf(final(queue)), *final(next) == *old(next) + 1,
        *final(ticket) == Some(*old(next)),
        final(queue)@ == old(queue)@.insert(*old(next), observer),
        fresh(final(queue)@, *final(next)),
))]
pub(super) fn subscribe<W>(
    queue: &mut BTreeMap<u128, W>,
    next: &mut u128,
    ticket: &mut Option<u128>,
    observer: W,
) {
    assert!(ticket.is_none());
    *ticket = Some(book(queue, next, observer));
}

/// Take the cancellation right once. A selected waiter owes one transfer.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(queue)),
    ensures
        btree_map_wf(final(queue)), final(ticket).is_none(),
        match *old(ticket) {
            None => out == (None::<W>, false) && final(queue)@ == old(queue)@,
            Some(id) => final(queue)@ == old(queue)@.remove(id)
                && (if old(queue)@.contains_key(id) {
                    out == (Some(old(queue)@[id]), false)
                } else { out == (None::<W>, true) }),
        },
))]
pub(super) fn abandon<W>(
    queue: &mut BTreeMap<u128, W>,
    ticket: &mut Option<u128>,
) -> (Option<W>, bool) {
    match ticket.take() {
        None => (None, false),
        Some(id) => {
            let removed = withdraw(queue, id);
            let transfer = forward(removed.is_some());
            (removed, transfer)
        }
    }
}

/// Put a waiter that lost a race for its unit back to its old place. It wakes
/// nobody, see `covered_retry` in proofs/fair_channel.rs. Returns whether the
/// ticket was absent, as it has to be.
#[cfg_attr(verus_only, verus_spec(absent =>
    requires btree_map_wf(old(queue)),
    ensures
        btree_map_wf(final(queue)), absent == !old(queue)@.contains_key(ticket),
        final(queue)@ == old(queue)@.insert(ticket, observer),
))]
pub(super) fn rejoin<W>(queue: &mut BTreeMap<u128, W>, ticket: u128, observer: W) -> bool {
    queue.insert(ticket, observer).is_none()
}
