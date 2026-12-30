//! Locked service. The wake list leaves the lock with the caller.
#[cfg(verus_only)]
use super::{cut, prefix, separate, stopped, Cut};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(verus_only)]
use vstd::{
    prelude::*,
    std_specs::btree::{btree_map_wf, btree_set_wf},
};

#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok == (!closed && waiting@.dom().is_empty() && units <= *old(free)),
        *final(free) + (if ok { units as int } else { 0int }) == *old(free),
))]
pub(super) fn take<W>(
    waiting: &BTreeMap<u64, (usize, W)>,
    closed: bool,
    free: &mut usize,
    units: usize,
) -> bool {
    let fits = !closed && waiting.is_empty() && units <= *free;
    if fits {
        *free -= units;
    }
    fits
}

/// Return a reservation at most once and give the next callers their turn.
#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(waiting)), btree_set_wf(old(served)), separate(old(waiting)@, old(served)@),
        old(served)@.contains(number) ==> *old(free) + units <= usize::MAX,
    ensures btree_map_wf(final(waiting)), btree_set_wf(final(served)), separate(final(waiting)@, final(served)@),
        stopped(final(waiting)@, *final(free)),
        out.1 == (if old(waiting)@.contains_key(number) { Some(old(waiting)@[number]) } else { None }),
        super::served_prefix(super::cancelled(cut(old(waiting),old(served),*old(free)),number,units),
            cut(final(waiting),final(served),*final(free)),out.0@),
))]
pub(super) fn leave<W>(
    waiting: &mut BTreeMap<u64, (usize, W)>,
    served: &mut BTreeSet<u64>,
    free: &mut usize,
    number: u64,
    units: usize,
) -> (Vec<W>, Option<(usize, W)>) {
    if served.remove(&number) {
        *free += units;
    }
    let previous = waiting.remove(&number);
    #[cfg(verus_only)]
    proof_decl! { let ghost start = cut(waiting,served,*free); }
    let wake = serve(waiting, served, free);
    #[cfg(verus_only)]
    proof! {
        let expected = super::cancelled(cut(old(waiting),old(served),*old(free)),number,units);
        assert(start == expected);
        assert(super::served_prefix(expected,cut(waiting,served,*free),wake@));
    }
    (wake, previous)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(waiting)), btree_set_wf(old(served)), separate(old(waiting)@, old(served)@),
    ensures btree_map_wf(final(waiting)), btree_set_wf(final(served)), separate(final(waiting)@, final(served)@),
        stopped(final(waiting)@, *final(free)),
        super::served_prefix(cut(old(waiting),old(served),*old(free)),
            cut(final(waiting),final(served),*final(free)), out@),
))]
pub(super) fn serve<W>(
    waiting: &mut BTreeMap<u64, (usize, W)>,
    served: &mut BTreeSet<u64>,
    free: &mut usize,
) -> Vec<W> {
    let mut wake = Vec::new();
    #[cfg(verus_only)]
    proof_decl! {
        let ghost initial = cut(waiting, served, *free);
        let ghost mut trace: Seq<(Cut<W>,u64)> = Seq::empty();
    }
    #[allow(
        clippy::while_let_loop,
        reason = "snapshot the map before the entry borrows it"
    )]
    #[cfg_attr(verus_only, verus_spec(invariant
        btree_map_wf(waiting), btree_set_wf(served), separate(waiting@, served@),
        prefix(initial, cut(waiting, served, *free), wake@, trace),
        ensures btree_map_wf(waiting), btree_set_wf(served), separate(waiting@,served@),
            prefix(initial, cut(waiting, served, *free), wake@, trace), stopped(waiting@,*free),
        decreases waiting@.dom().len(),
    ))]
    loop {
        #[cfg(verus_only)]
        proof_decl! { let ghost before = cut(waiting, served, *free); let ghost prior = wake@; }
        let Some(first) = waiting.first_entry() else {
            #[cfg(verus_only)]
            proof! { assert(stopped(waiting@,*free)); }
            break;
        };
        let units = first.get().0;
        if units > *free {
            #[cfg(verus_only)]
            proof_decl! { let ghost head = crate::std_specs::pair(first).0; let ghost entry = first; }
            {
                let _kept = first;
            }
            #[cfg(verus_only)]
            proof! {
                broadcast use crate::std_specs::entry_kept;
                assert forall|i:u64| #[trigger] before.0.contains_key(i) implies head <= i by {};
                assert(stopped(before.0,*free));
                assert(has_resolved(entry));
                assert(waiting@ == before.0);
            }
            break;
        }
        *free -= units;
        let (number, (_, waker)) = first.remove_entry();
        served.insert(number);
        wake.push(waker);
        #[cfg(verus_only)]
        proof! {
            assert forall|i:u64| #[trigger] before.0.contains_key(i) implies number <= i by {};
            assert(waiting@.dom() =~= before.0.dom().remove(number));
            assert(trace.push((before,number)).drop_last() =~= trace);
            assert(wake@.drop_last() =~= prior);
            assert(prefix(initial, before, wake@.drop_last(), trace));
            assert(served@ == before.1.insert(number));
            assert(!before.1.contains(number));
            assert(*free + before.0[number].0 == before.2);
            trace = trace.push((before,number));
            reveal_with_fuel(prefix, 2);
            assert(prefix(initial, cut(waiting, served, *free), wake@, trace));
        }
    }
    wake
}
