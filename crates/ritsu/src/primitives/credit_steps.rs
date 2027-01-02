//! Semaphore and Notify serialize these transitions under the queue lock.
//! A selected ticket owns one credit until a poll or drop consumes it.
//!
//! The contracts use definitions from proofs/specs/credits.rs.
use super::{abandon, extract, merge_signal, refresh, release_credit, subscribe, take_signal};
#[cfg(verus_only)]
use super::{fresh, given, in_queue};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// Store a credit or transfer it to the oldest registration.
#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(free) < usize::MAX, btree_map_wf(old(q)),
    ensures
        btree_map_wf(final(q)),
        given(old(q)@, *old(free), final(q)@, *final(free), out, coalesce),
))]
pub(super) fn give<W>(
    q: &mut BTreeMap<u128, W>,
    free: &mut usize,
    coalesce: bool,
) -> Option<(u128, W)> {
    if merge_signal(coalesce, *free) {
        return None;
    }
    let (available, handoff) = release_credit(*free, !q.is_empty());
    *free = available;
    if handoff {
        extract(q)
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(q)), fresh(old(q)@, *old(next)),
        *old(next) < u128::MAX || old(ticket).is_some() || *old(free) > 0,
    ensures
        btree_map_wf(final(q)), fresh(final(q)@, *final(next)),
        out.0 == final(ticket).is_none(),
        if in_queue(old(q)@, *old(ticket)) {
            let id = old(ticket).unwrap();
            out == (false, Some(old(q)@[id])) && *final(ticket) == *old(ticket)
                && *final(free) == *old(free) && *final(next) == *old(next)
                && final(q)@ == old(q)@.insert(id, wake)
        } else if old(ticket).is_none() && *old(free) == 0 {
            out == (false, None::<W>) && *final(ticket) == Some(*old(next))
                && *final(free) == 0 && *final(next) == *old(next) + 1
                && final(q)@ == old(q)@.insert(*old(next), wake)
        } else {
            out == (true, Some(wake)) && *final(next) == *old(next) && final(q)@ == old(q)@
                && *final(free) + (if old(ticket).is_none() { 1int } else { 0int }) == *old(free)
        },
))]
#[inline]
pub(super) fn poll_credit<W>(
    q: &mut BTreeMap<u128, W>,
    next: &mut u128,
    ticket: &mut Option<u128>,
    free: &mut usize,
    wake: W,
) -> (bool, Option<W>) {
    match *ticket {
        Some(id) => match refresh(q, id, wake) {
            Ok(old) => (false, Some(old)),
            Err(unused) => {
                *ticket = None;
                (true, Some(unused))
            }
        },
        None => {
            if take_signal(free) {
                (true, Some(wake))
            } else {
                subscribe(q, next, ticket, wake);
                (false, None)
            }
        }
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(q)), *old(free) < usize::MAX,
    ensures
        btree_map_wf(final(q)), final(ticket).is_none(),
        if old(ticket).is_none() {
            final(q)@ == old(q)@ && *final(free) == *old(free)
                && out == (None::<W>, None::<(u128, W)>)
        } else if in_queue(old(q)@, *old(ticket)) {
            let id = old(ticket).unwrap();
            out == (Some(old(q)@[id]), None::<(u128, W)>)
                && final(q)@ == old(q)@.remove(id) && *final(free) == *old(free)
        } else {
            out.0.is_none() && given(old(q)@.remove(old(ticket).unwrap()), *old(free),
                final(q)@, *final(free), out.1, coalesce)
        },
))]
pub(super) fn cancel_credit<W>(
    q: &mut BTreeMap<u128, W>,
    ticket: &mut Option<u128>,
    free: &mut usize,
    coalesce: bool,
) -> (Option<W>, Option<(u128, W)>) {
    let (removed, transfer) = abandon(q, ticket);
    let wake = if transfer {
        give(q, free, coalesce)
    } else {
        None
    };
    (removed, wake)
}

/// A queued waiter refreshes or receives an already committed grant.
#[cfg_attr(verus_only, verus_spec(due => ensures due == (ticket.is_none() && free > 0)))]
pub(super) fn needs_budget(ticket: Option<u128>, free: usize) -> bool {
    ticket.is_none() && free > 0
}
