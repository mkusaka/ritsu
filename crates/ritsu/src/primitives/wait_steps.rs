//! FIFO waiters in a map from increasing tickets to observers.
//!
//! Event, Mutex, permit selection and two channels share these operations.
//! None of them invokes or destroys an observer, so all can run under a lock.
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{laws_cmp::obeys_cmp, prelude::*, std_specs::btree::*, std_specs::iter::IteratorSpec};

/// The ticket after `id`. Tickets are never reused.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.is_none() <==> id == u128::MAX,
        out.is_some() ==> out.unwrap() == id + 1,
))]
pub fn next_ticket(id: u128) -> Option<u128> {
    if id == u128::MAX {
        None
    } else {
        Some(id + 1)
    }
}

/// Whether a cancelled waiter has to pass on a grant. It has one if its
/// ticket was already gone from the map.
#[cfg_attr(verus_only, verus_spec(out => ensures out == !removed))]
pub fn forward(removed: bool) -> bool {
    !removed
}

/// Add a waiter at the end of the queue and return its ticket.
#[cfg_attr(verus_only, verus_spec(id =>
    requires
        btree_map_wf(old(map)),
        forall|i: u128| #[trigger] old(map)@.contains_key(i) ==> i < *old(next),
        *old(next) < u128::MAX,
    ensures
        id == *old(next),
        *final(next) == id + 1,
        btree_map_wf(final(map)),
        final(map)@ == old(map)@.insert(id, value),
        forall|i: u128| #[trigger] final(map)@.contains_key(i) ==> i < *final(next),
))]
pub fn book<W>(map: &mut BTreeMap<u128, W>, next: &mut u128, value: W) -> u128 {
    let id = *next;
    *next = next_ticket(id).unwrap();
    let replaced = map.insert(id, value);
    assert!(replaced.is_none());
    id
}

/// Replace the observer of a waiter and return the previous one. Returns the
/// new observer if the waiter has already been selected.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(map)),
    ensures
        btree_map_wf(final(map)),
        final(map)@.dom() == old(map)@.dom(),
        if old(map)@.contains_key(id) {
            out == Ok::<W, W>(old(map)@[id]) && final(map)@ == old(map)@.insert(id, value)
        } else {
            out == Err::<W, W>(value) && final(map)@ == old(map)@
        },
))]
pub fn refresh<W>(map: &mut BTreeMap<u128, W>, id: u128, value: W) -> Result<W, W> {
    match map.get_mut(&id) {
        Some(old) => {
            let mut prior = value;
            std::mem::swap(old, &mut prior);
            Ok(prior)
        }
        None => Err(value),
    }
}

/// Remove one waiter.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(map)),
    ensures
        btree_map_wf(final(map)),
        final(map)@ == old(map)@.remove(id),
        out == (if old(map)@.contains_key(id) { Some(old(map)@[id]) } else { None }),
))]
pub fn withdraw<W>(map: &mut BTreeMap<u128, W>, id: u128) -> Option<W> {
    map.remove(&id)
}

/// A new exclusive borrower can reuse a waiting key, never a detached one.
#[cfg_attr(verus_only, verus_spec(
    requires btree_map_wf(map),
    ensures
        old(ticket).is_some() ==> *final(ticket) == *old(ticket),
        final(ticket).is_none() ==> map@ == Map::<u128, W>::empty(),
        old(ticket).is_none() && final(ticket).is_some() ==> {
            let k = final(ticket).unwrap();
            map@.contains_key(k) && forall|j: u128| #[trigger] map@.contains_key(j) ==> k <= j
        },
))]
pub fn recover<W>(map: &BTreeMap<u128, W>, ticket: &mut Option<u128>) {
    if ticket.is_none() {
        *ticket = first(map);
    }
}

/// The ticket that has waited longest.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(map),
    ensures match out {
        Some(k) => map@.contains_key(k) && forall|j: u128| #[trigger] map@.contains_key(j) ==> k <= j,
        None => map@ == Map::<u128, W>::empty(),
    },
))]
pub fn first<W>(map: &BTreeMap<u128, W>) -> Option<u128> {
    let keys = map.keys();
    #[cfg(verus_only)]
    proof! {
        let ks = keys.remaining();
        assert(key_obeys_cmp_spec::<u128>());
        assert(ks.unref().to_set() == map@.dom());
        assert(increasing_seq(ks));
        assert(obeys_cmp::<u128>());
        if ks.len() > 0 {
            assert(ks.unref().to_set().contains(ks.unref()[0]));
            assert forall|j: u128| #[trigger] map@.contains_key(j) implies *ks[0] <= j by {
                assert(ks.unref().contains(j));
                let i = choose|i: int| 0 <= i < ks.unref().len() && ks.unref()[i] == j;
                assert(*ks[i] == j);
                if i > 0 {
                    assert(<&u128 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(&ks[0], &ks[i]) is Less);
                    assert(<u128 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(ks[0], ks[i]) is Less);
                }
            }
        } else {
            assert(ks.unref() =~= Seq::<u128>::empty());
            assert(map@ =~= Map::<u128, W>::empty());
        }
    }
    let mut iter = keys;
    iter.next().copied()
}

/// Remove the waiter that has waited longest.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(map)),
    ensures
        btree_map_wf(final(map)),
        match out {
            Some((k, w)) => {
                &&& old(map)@.contains_key(k) && old(map)@[k] == w
                &&& final(map)@ == old(map)@.remove(k)
                &&& forall|j: u128| #[trigger] old(map)@.contains_key(j) ==> k <= j
            },
            None => old(map)@ == Map::<u128, W>::empty() && final(map)@ == old(map)@,
        },
))]
pub fn extract<W>(map: &mut BTreeMap<u128, W>) -> Option<(u128, W)> {
    let key = first(map)?;
    Some((key, withdraw(map, key).unwrap()))
}

/// Remove every waiter.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(map)),
    ensures
        btree_map_wf(final(map)),
        btree_map_wf(&out),
        final(map)@ == Map::<u128, W>::empty(),
        out@ == old(map)@,
))]
pub fn detach<W>(map: &mut BTreeMap<u128, W>) -> BTreeMap<u128, W> {
    let mut batch = BTreeMap::new();
    std::mem::swap(map, &mut batch);
    batch
}
