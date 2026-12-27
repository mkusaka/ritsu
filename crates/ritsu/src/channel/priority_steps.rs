//! Smaller keys go first. The low word encodes a unique arrival serial
//! independent of the priority byte.
#[cfg(verus_only)]
use super::{extend, history, key};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == key(priority,sequence),
))]
fn order(priority: u8, sequence: u64) -> u128 {
    ((u8::MAX - priority) as u128) * 18446744073709551616u128 + sequence as u128
}

/// Commit once. The final serial is usable but seals admission.
#[cfg_attr(verus_only, verus_spec(seal =>
    requires !*old(closed),btree_map_wf(old(queue)),history(old(queue)@,*old(next) as int),
    ensures
        *final(closed)==seal,
        btree_map_wf(final(queue)),seal==(*old(next)==u64::MAX),
        *final(next)==if seal {*old(next) as int} else {*old(next)+1},
        final(queue)@==old(queue)@.insert(key(priority,*old(next)) as u128,(priority,value)),
        history(final(queue)@,*old(next)+1),
        !old(queue)@.contains_key(key(priority,*old(next)) as u128),
))]
pub(super) fn enqueue<T>(
    queue: &mut BTreeMap<u128, (u8, T)>,
    next: &mut u64,
    closed: &mut bool,
    priority: u8,
    value: T,
) -> bool {
    #[cfg(verus_only)]
    proof! {
        extend(queue@,*next,priority,value);
    }
    let key = order(priority, *next);
    let prior = queue.insert(key, (priority, value));
    assert!(prior.is_none());
    if *next == u64::MAX {
        *closed = true;
        true
    } else {
        *next += 1;
        false
    }
}

/// Reuse serials only after the final queued item has left. Closing the
/// channel on exhaustion is permanent regardless of this reset.
#[inline]
#[cfg_attr(verus_only, verus_spec(
    ensures *final(next)==if empty {0u64} else {*old(next)},
))]
pub(super) fn reset_after_extract(next: &mut u64, empty: bool) {
    if empty {
        *next = 0;
    }
}
