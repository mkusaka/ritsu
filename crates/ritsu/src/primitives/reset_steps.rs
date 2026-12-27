//! Manual-reset subscriptions and the stored auto-reset signal.
#[cfg(verus_only)]
use super::fresh;
use super::{book, detach};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// A raised gate returns the reserved sentinel without consuming a ticket.
#[cfg_attr(verus_only, verus_spec(ticket =>
    requires btree_map_wf(old(queue)), fresh(old(queue)@,*old(next)), raised || *old(next)<u128::MAX,
    ensures btree_map_wf(final(queue)), fresh(final(queue)@,*final(next)),
        if raised {
            ticket==u128::MAX && *final(next)==*old(next) && final(queue)@==old(queue)@
        } else {
            ticket==*old(next) && *final(next)==ticket+1 && final(queue)@==old(queue)@.insert(ticket,None)
        },
))]
pub(super) fn enter<W>(
    queue: &mut BTreeMap<u128, Option<W>>,
    next: &mut u128,
    raised: bool,
) -> u128 {
    if raised {
        u128::MAX
    } else {
        book(queue, next, None)
    }
}

/// Only the first set since reset owns the detached waiter batch.
#[cfg_attr(verus_only, verus_spec(batch =>
    requires btree_map_wf(old(queue)), *old(raised) ==> old(queue)@==Map::<u128,W>::empty(),
    ensures btree_map_wf(final(queue)),*final(raised),final(queue)@==Map::<u128,W>::empty(),
        if *old(raised) {batch.is_none()}
        else {batch.is_some() && btree_map_wf(&batch.unwrap()) && batch.unwrap()@==old(queue)@},
))]
pub(super) fn raise<W>(
    queue: &mut BTreeMap<u128, W>,
    raised: &mut bool,
) -> Option<BTreeMap<u128, W>> {
    if *raised {
        return None;
    }
    *raised = true;
    Some(detach(queue))
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures !*final(raised), out==*old(raised),
))]
pub(super) fn reset_flag(raised: &mut bool) -> bool {
    let old = *raised;
    *raised = false;
    old
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out==(*old(free)>0), *final(free) + (if out {1int} else {0int}) == *old(free),
))]
pub(super) fn take_signal(free: &mut usize) -> bool {
    if *free == 0 {
        return false;
    }
    *free -= 1;
    true
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out==(coalesce && free>0),
))]
pub(super) fn merge_signal(coalesce: bool, free: usize) -> bool {
    coalesce && free != 0
}
