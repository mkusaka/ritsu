//! Mutex queue transitions. Only the owner of a selected ticket may
//! take a reserved payload. Return observers to the unlocked caller.
//!
//! The contracts use definitions from proofs/specs/locks.rs.
use super::{abandon, extract, refresh, subscribe};
#[cfg(verus_only)]
use super::{fresh, pending, selected};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// A new caller cannot overtake a waiter that has already been selected.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures if reserved {out.is_none() && *final(slot)==*old(slot)}
        else {out==*old(slot) && final(slot).is_none()},
))]
pub(super) fn take_unreserved<T>(slot: &mut Option<T>, reserved: bool) -> Option<T> {
    if reserved {
        None
    } else {
        slot.take()
    }
}

/// Reserve the payload for the oldest waiter before returning its observer.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(queue)),
    ensures btree_map_wf(final(queue)), selected(old(queue)@,final(queue)@,out),
        *final(reserved)==out.is_some(),
))]
pub(super) fn select_lock<W>(
    queue: &mut BTreeMap<u128, W>,
    reserved: &mut bool,
) -> Option<(u128, W)> {
    let choice = extract(queue);
    *reserved = choice.is_some();
    choice
}

/// Inspect the old observer before cloning a replacement on a repeated poll.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(queue), *old(reserved) ==> old(slot).is_some(),
    ensures
        if pending(queue@,*old(ticket)) {
            out.1.is_some() && *out.1.unwrap()==queue@[old(ticket).unwrap()]
        } else {out.1.is_none()},
        if *old(reserved) && old(ticket).is_some() && !pending(queue@,*old(ticket)) {
            out.0==*old(slot) && out.0.is_some() && final(slot).is_none()
                && !*final(reserved) && final(ticket).is_none()
        } else {
            out.0.is_none() && *final(slot)==*old(slot) && *final(reserved)==*old(reserved)
                && *final(ticket)==*old(ticket)
        },
))]
pub(super) fn claim_mutex<'a, T, W>(
    slot: &mut Option<T>,
    reserved: &mut bool,
    queue: &'a BTreeMap<u128, W>,
    ticket: &mut Option<u128>,
) -> (Option<T>, Option<&'a W>) {
    if let Some(id) = *ticket {
        if let Some(prior) = queue.get(&id) {
            return (None, Some(prior));
        }
        if *reserved {
            *ticket = None;
            *reserved = false;
            return (slot.take(), None);
        }
    }
    (None, None)
}

/// Enroll, refresh in place or redeem a reservation under the queue lock.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(queue)), fresh(old(queue)@,*old(next)),
        *old(next)<u128::MAX || old(ticket).is_some() || (old(slot).is_some() && !*old(reserved)),
        *old(reserved) ==> old(slot).is_some(),
        old(ticket).is_some() && !pending(old(queue)@,*old(ticket)) ==> *old(reserved),
    ensures
        btree_map_wf(final(queue)), fresh(final(queue)@,*final(next)),
        out.0.is_some() == final(ticket).is_none(),
        if pending(old(queue)@,*old(ticket)) {
            let id=old(ticket).unwrap();
            out==(None::<T>,Some(old(queue)@[id]))
                && final(queue)@==old(queue)@.insert(id,wake)
                && *final(next)==*old(next) && *final(ticket)==*old(ticket)
                && *final(slot)==*old(slot) && *final(reserved)==*old(reserved)
        } else if old(ticket).is_none() && (*old(reserved) || old(slot).is_none()) {
            out==(None::<T>,None::<W>)
                && *final(ticket)==Some(*old(next)) && *final(next)==*old(next)+1
                && final(queue)@==old(queue)@.insert(*old(next),wake)
                && *final(slot)==*old(slot) && *final(reserved)==*old(reserved)
        } else {
            out==(*old(slot),Some(wake)) && out.0.is_some()
                && *final(next)==*old(next) && final(queue)@==old(queue)@
                && final(slot).is_none() && !*final(reserved)
        },
))]
pub(super) fn poll_lock<T, W>(
    slot: &mut Option<T>,
    reserved: &mut bool,
    queue: &mut BTreeMap<u128, W>,
    next: &mut u128,
    ticket: &mut Option<u128>,
    wake: W,
) -> (Option<T>, Option<W>) {
    let unused = match *ticket {
        Some(id) => match refresh(queue, id, wake) {
            Ok(old) => return (None, Some(old)),
            Err(current) => {
                assert!(*reserved);
                *reserved = false;
                *ticket = None;
                current
            }
        },
        None => {
            if *reserved || slot.is_none() {
                subscribe(queue, next, ticket, wake);
                return (None, None);
            }
            wake
        }
    };
    (slot.take(), Some(unused))
}

/// Withdraw a queued ticket or forward its already assigned turn.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(queue)),
        old(ticket).is_some() && !pending(old(queue)@,*old(ticket)) ==> *old(reserved),
    ensures
        btree_map_wf(final(queue)), final(ticket).is_none(),
        if old(ticket).is_none() {
            out==(None::<W>,None::<(u128,W)>) && final(queue)@==old(queue)@
                && *final(reserved)==*old(reserved)
        } else if pending(old(queue)@,*old(ticket)) {
            let id=old(ticket).unwrap();
            out==(Some(old(queue)@[id]),None::<(u128,W)>)
                && final(queue)@==old(queue)@.remove(id) && *final(reserved)==*old(reserved)
        } else {
            out.0.is_none() && selected(old(queue)@.remove(old(ticket).unwrap()),final(queue)@,out.1)
                && *final(reserved)==out.1.is_some()
        },
))]
pub(super) fn cancel_lock<W>(
    queue: &mut BTreeMap<u128, W>,
    reserved: &mut bool,
    ticket: &mut Option<u128>,
) -> (Option<W>, Option<(u128, W)>) {
    let (removed, transfer) = abandon(queue, ticket);
    let wake = if transfer {
        select_lock(queue, reserved)
    } else {
        None
    };
    (removed, wake)
}
