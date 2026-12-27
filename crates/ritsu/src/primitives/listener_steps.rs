//! The ticket of an event listener.
use super::refresh;
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// Whether the listener still waits. The largest ticket marks one that was
/// notified.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (ticket < u128::MAX)))]
pub fn listening(ticket: u128) -> bool {
    ticket != u128::MAX
}

/// Replace the observer of a waiting listener and return the previous one. If
/// the listener was notified, record that and return the new observer.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(queue)),
        *old(ticket) < u128::MAX,
    ensures
        btree_map_wf(final(queue)),
        final(queue)@.dom() == old(queue)@.dom(),
        if old(queue)@.contains_key(*old(ticket)) {
            &&& *final(ticket) == *old(ticket)
            &&& out == Ok::<W, W>(old(queue)@[*old(ticket)])
            &&& final(queue)@ == old(queue)@.insert(*old(ticket), next)
        } else {
            &&& *final(ticket) == u128::MAX
            &&& out == Err::<W, W>(next)
            &&& final(queue)@ == old(queue)@
        },
))]
pub fn poll_listener<W>(queue: &mut BTreeMap<u128, W>, ticket: &mut u128, next: W) -> Result<W, W> {
    match refresh(queue, *ticket, next) {
        Ok(old) => Ok(old),
        Err(unused) => {
            *ticket = u128::MAX;
            Err(unused)
        }
    }
}
