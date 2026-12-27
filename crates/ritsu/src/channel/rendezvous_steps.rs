//! FIFO pairing and payload transfer form a single critical section.
#[cfg(verus_only)]
use super::head;
use super::{extract, withdraw};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

/// Install the sender's payload at its fresh waiter ticket.
#[cfg_attr(verus_only, verus_spec(
    requires btree_map_wf(old(values)), !old(values)@.contains_key(key),
    ensures btree_map_wf(final(values)), final(values)@ == old(values)@.insert(key, value),
))]
pub(super) fn deposit<T>(values: &mut BTreeMap<u128, T>, key: u128, value: T) {
    let prior = values.insert(key, value);
    assert!(prior.is_none());
}

/// A successful receive takes the oldest observer and that sender's value.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(writers)), btree_map_wf(old(offers)),
        old(writers)@.dom() == old(offers)@.dom(),
    ensures
        btree_map_wf(final(writers)), btree_map_wf(final(offers)),
        final(writers)@.dom() == final(offers)@.dom(),
        match out {
            Some((observer, value)) => exists|id: u128| head(old(writers)@, id, observer)
                && final(writers)@ == #[trigger] old(writers)@.remove(id)
                && value == old(offers)@[id] && final(offers)@ == old(offers)@.remove(id),
            None => old(writers)@ == Map::<u128, W>::empty()
                && final(writers)@ == old(writers)@ && final(offers)@ == old(offers)@,
        },
))]
// Keep both mutations visible to Verus without a closure capturing offers.
#[allow(clippy::manual_map)]
pub(super) fn accept<T, W>(
    writers: &mut BTreeMap<u128, W>,
    offers: &mut BTreeMap<u128, T>,
) -> Option<(W, T)> {
    match extract(writers) {
        Some((id, observer)) => Some((observer, withdraw(offers, id).unwrap())),
        None => None,
    }
}
