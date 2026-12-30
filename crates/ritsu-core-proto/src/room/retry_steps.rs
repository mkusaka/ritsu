//! Locked admission steps. Selecting a grant spends a seat; selecting a retry does not.
use std::collections::{BTreeMap, BTreeSet};
#[cfg(verus_only)]
use vstd::{
    prelude::*,
    std_specs::btree::{btree_map_wf, btree_set_wf},
};

#[cfg_attr(verus_only, verus_spec(old_wake =>
    requires btree_map_wf(old(line)), old(place).is_none() ==> *old(next) < u64::MAX,
    ensures btree_map_wf(final(line)), final(place).is_some(),
        old(place).is_some() ==> *final(place) == *old(place) && *final(next) == *old(next),
        old(place).is_none() ==> *final(next) == *old(next) + 1 && *final(place) == Some(*final(next)),
        ({ let k = final(place).unwrap();
            &&& final(line)@ == old(line)@.insert(k,wake)
            &&& old_wake == if old(line)@.contains_key(k) { Some(old(line)@[k]) } else { None }
        }),
))]
pub(super) fn bind<W>(
    line: &mut BTreeMap<u64, W>,
    next: &mut u64,
    place: &mut Option<u64>,
    wake: W,
) -> Option<W> {
    let id = match *place {
        Some(id) => id,
        None => {
            *next += 1;
            *place = Some(*next);
            *next
        }
    };
    line.insert(id, wake)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(line)),
    ensures btree_map_wf(final(line)),
        out.0 == if old(line)@.contains_key(id) { Some(old(line)@[id]) } else { None },
        out.1.is_some() == (!closed && !passed && !old(line)@.contains_key(id) && !old(line)@.dom().is_empty()),
        match out.1 {
            None => final(line)@ == old(line)@.remove(id),
            Some((k,w)) => old(line)@.contains_key(k) && w == old(line)@[k] && final(line)@ == old(line)@.remove(k)
                && forall|i:u64| #[trigger] old(line)@.contains_key(i) ==> k <= i,
        },
))]
pub(super) fn leave<W>(
    line: &mut BTreeMap<u64, W>,
    id: u64,
    closed: bool,
    passed: bool,
) -> (Option<W>, Option<(u64, W)>) {
    let old = line.remove(&id);
    let pass = !closed && !passed && old.is_none();
    let next = if pass { first(line) } else { None };
    (old, next)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(line)),
    ensures btree_map_wf(final(line)), match out {
        None => old(line)@.dom().is_empty() && final(line)@ == old(line)@,
        Some((k,w)) => old(line)@.contains_key(k) && w == old(line)@[k] && final(line)@ == old(line)@.remove(k)
            && forall|i:u64| #[trigger] old(line)@.contains_key(i) ==> k <= i,
    },
))]
fn first<W>(line: &mut BTreeMap<u64, W>) -> Option<(u64, W)> {
    let entry = line.first_entry()?;
    let pair = entry.remove_entry();
    #[cfg(verus_only)]
    proof! { assert forall|i:u64| #[trigger] old(line)@.contains_key(i) implies pair.0 <= i by {}; }
    Some(pair)
}

#[cfg_attr(verus_only, verus_spec(before =>
    requires *old(free) + units <= usize::MAX,
    ensures before == *old(free), *final(free) == *old(free) + units,
))]
pub(super) fn credit(free: &mut usize, units: usize) -> usize {
    let before = *free;
    *free += units;
    before
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Choice<G, R> {
    Grant(G),
    Retry(u64, R),
}

// Only the runtime seat room mixes lines. Every grant there costs one.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(grants)), btree_map_wf(old(retries)), btree_set_wf(old(served)),
        !old(grants)@.dom().is_empty(), !old(retries)@.dom().is_empty(), *old(free) > 0,
        super::super::separate(old(grants)@,old(served)@),
        forall|k:u64| #[trigger] old(grants)@.contains_key(k) ==> old(grants)@[k].0 == 1,
    ensures btree_map_wf(final(grants)), btree_map_wf(final(retries)), btree_set_wf(final(served)),
        super::super::separate(final(grants)@,final(served)@),
        super::contest(old(grants)@,old(retries)@,*old(retry_next),
            final(grants)@,final(retries)@,*final(retry_next),out),
        match out {
            Choice::Retry(_,_) => *final(free) == *old(free) && final(served)@ == old(served)@,
            Choice::Grant(_) => *final(free) + 1 == *old(free) &&
                final(served)@ == old(served)@.union(old(grants)@.dom().difference(final(grants)@.dom())),
        },
))]
pub(super) fn contest<G, R>(
    grants: &mut BTreeMap<u64, (usize, G)>,
    retries: &mut BTreeMap<u64, R>,
    served: &mut BTreeSet<u64>,
    free: &mut usize,
    retry_next: &mut bool,
) -> Choice<G, R> {
    if *retry_next {
        *retry_next = false;
        let (id, binding) = first(retries).unwrap();
        Choice::Retry(id, binding)
    } else {
        *retry_next = true;
        let (id, (units, wake)) = first(grants).unwrap();
        *free -= units;
        served.insert(id);
        #[cfg(verus_only)]
        proof! {
            assert(served@ =~= old(served)@.union(old(grants)@.dom().difference(grants@.dom())));
            assert(super::removed(old(grants)@,grants@,id,(units,wake)));
        }
        Choice::Grant(wake)
    }
}

// Several returns to one stopped word can settle under one lock. Do not
// offer again for places already free when this batch arrived.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(line)),
    ensures btree_map_wf(final(line)), super::batch(old(line)@, final(line)@,out@),
        out@.len() <= if free > before { free-before } else { 0int },
        !final(line)@.dom().is_empty() ==> out@.len() == if free > before { free-before } else { 0int },
))]
pub(super) fn offer<W>(line: &mut BTreeMap<u64, W>, before: usize, free: usize) -> Vec<(u64, W)> {
    let mut calls = Vec::new();
    let count = free.saturating_sub(before);
    #[cfg_attr(verus_only, verus_spec(
        invariant btree_map_wf(line), calls@.len() <= count, super::batch(old(line)@,line@,calls@),
        ensures btree_map_wf(line), calls@.len() <= count, super::batch(old(line)@,line@,calls@),
            calls@.len() == count || line@.dom().is_empty(),
        decreases count - calls@.len(),
    ))]
    while calls.len() < count {
        #[cfg(verus_only)]
        proof_decl! { let ghost prev = line@; let ghost emitted = calls@; }
        let Some(pair) = first(line) else { break };
        calls.push(pair);
        #[cfg(verus_only)]
        proof! { super::append(old(line)@,prev,emitted,pair); }
    }
    calls
}

// The candidate is the first key above failed, not necessarily in this cohort.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(line)), super::above(old(line)@,failed,candidate),
    ensures btree_map_wf(final(line)), super::handoff(old(line)@,final(line)@,failed,limit,out),
))]
pub(super) fn successor<W>(
    line: &mut BTreeMap<u64, W>,
    failed: u64,
    limit: u64,
    candidate: Option<u64>,
) -> Option<(u64, W)> {
    let id = candidate?;
    if id <= failed || id > limit {
        return None;
    }
    let waker = line.remove(&id)?;
    Some((id, waker))
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(line)),
    ensures btree_map_wf(final(line)), btree_map_wf(&out), out@ == old(line)@, final(line)@ == Map::<u64,W>::empty(),
))]
pub(super) fn close<W>(line: &mut BTreeMap<u64, W>) -> BTreeMap<u64, W> {
    let mut all = BTreeMap::new();
    std::mem::swap(line, &mut all);
    all
}
