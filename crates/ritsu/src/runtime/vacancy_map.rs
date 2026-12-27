// Vacancy registration and withdrawal under the caller's queue lock.
// Return every displaced observer for disposal after the lock is released.
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(parked)),
        old(ticket).is_none() ==> *old(next) < u64::MAX,
    ensures btree_map_wf(final(parked)), final(ticket).is_some(),
        old(ticket).is_some() ==> *final(ticket) == *old(ticket) && *final(next) == *old(next),
        old(ticket).is_none() ==> *final(next) == *old(next) + 1 && *final(ticket) == Some(*final(next)),
        ({
            let id = final(ticket).unwrap();
            let m = old(parked)@;
            &&& final(parked)@ == m.insert(id, wake)
            &&& out == if m.contains_key(id) { Some(m[id]) } else { None }
        }),
))]
pub(super) fn register<W>(
    parked: &mut BTreeMap<u64, W>,
    next: &mut u64,
    ticket: &mut Option<u64>,
    wake: W,
) -> Option<W> {
    let id = match *ticket {
        Some(id) => id,
        None => {
            *next += 1;
            *ticket = Some(*next);
            *next
        }
    };
    parked.insert(id, wake)
}

// An absent ticket has already been selected. Pass its opportunity on.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(parked)),
    ensures btree_map_wf(final(parked)), final(parked)@ == old(parked)@.remove(id),
        out == if old(parked)@.contains_key(id) { (Some(old(parked)@[id]), false) } else { (None, true) },
))]
pub(super) fn remove<W>(parked: &mut BTreeMap<u64, W>, id: u64) -> (Option<W>, bool) {
    match parked.remove(&id) {
        Some(wake) => (Some(wake), false),
        None => (None, true),
    }
}

// Transfer the entire cohort before invoking any shutdown callbacks.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(parked)),
    ensures btree_map_wf(final(parked)), btree_map_wf(&out),
        out@ == old(parked)@, final(parked)@ == Map::<u64, W>::empty(),
))]
pub(super) fn detach<W>(parked: &mut BTreeMap<u64, W>) -> BTreeMap<u64, W> {
    let mut cohort = BTreeMap::new();
    std::mem::swap(parked, &mut cohort);
    cohort
}
