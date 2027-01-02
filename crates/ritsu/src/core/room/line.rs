//! Locked service. The wake list leaves the lock with the caller.
#[cfg(verus_only)]
use super::{cut, prefix, separate, stopped, Cut};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(verus_only)]
use vstd::{
    prelude::*,
    std_specs::btree::{btree_map_wf, btree_set_wf},
};

/// Debit the batch under the lock. One unit goes to the caller, the rest to the part.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures match out {
        None => (*old(free) == 0 || batch == 0) && *final(free) == *old(free),
        Some(n) => n + 1 == if *old(free) < batch { *old(free) as int } else { batch as int }
            && *final(free) + n + 1 == *old(free)
            && forall|w: u64| (w & 0x7fff_ffff) + n <= 0x7fff_ffff ==>
                (#[trigger] add(w, n) >> 31) == (w >> 31)
                && (add(w, n) & 0x7fff_ffff) == (w & 0x7fff_ffff) + n,
    },
))]
pub(super) fn refill_credit(free: &mut usize, batch: usize) -> Option<u64> {
    let units = (*free).min(batch);
    if units == 0 {
        return None;
    }
    *free -= units;
    let credit = units as u64 - 1;
    #[cfg(verus_only)]
    proof! {
        assert forall|w: u64| (w & 0x7fff_ffff) + credit <= 0x7fff_ffff implies
            (#[trigger] add(w, credit) >> 31) == (w >> 31)
            && (add(w, credit) & 0x7fff_ffff) == (w & 0x7fff_ffff) + credit by {
            assert((add(w, credit) >> 31) == (w >> 31)
                && (add(w, credit) & 0x7fff_ffff) == (w & 0x7fff_ffff) + credit)
                by(bit_vector) requires (w & 0x7fff_ffff) + credit <= 0x7fff_ffff;
        }
    }
    Some(credit)
}

// The same gate for a stock refill and a direct take.
#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok == (!closed && waiting@.dom().is_empty()),
))]
pub(super) fn may_take<W>(waiting: &BTreeMap<u64, (usize, W)>, closed: bool) -> bool {
    !closed && waiting.is_empty()
}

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
    let fits = may_take(waiting, closed) && units <= *free;
    if fits {
        *free -= units;
    }
    fits
}

#[cfg_attr(verus_only, verus_spec(all =>
    requires btree_map_wf(old(waiting)),
    ensures btree_map_wf(final(waiting)), final(waiting)@.dom().is_empty(), all@ == old(waiting)@,
))]
pub(super) fn close<W>(waiting: &mut BTreeMap<u64, (usize, W)>) -> BTreeMap<u64, (usize, W)> {
    let mut all = BTreeMap::new();
    std::mem::swap(waiting, &mut all);
    all
}

#[cfg_attr(verus_only, verus_spec(id =>
    requires btree_map_wf(old(waiting)), *old(next) < u64::MAX,
        forall|k:u64| #[trigger] old(waiting)@.contains_key(k) ==> k < *old(next),
    ensures btree_map_wf(final(waiting)), id == *old(next), *final(next) == id + 1,
        final(waiting)@ == old(waiting)@.insert(id,(units,wake)),
        forall|k:u64| #[trigger] old(waiting)@.contains_key(k) ==> k < id,
))]
pub(super) fn join<W>(
    waiting: &mut BTreeMap<u64, (usize, W)>,
    next: &mut u64,
    units: usize,
    wake: W,
) -> u64 {
    let id = *next;
    *next += 1;
    waiting.insert(id, (units, wake));
    id
}

#[cfg_attr(verus_only, verus_spec(previous =>
    requires btree_map_wf(old(waiting)),
    ensures btree_map_wf(final(waiting)),
        if old(waiting)@.contains_key(id) {
            previous == Ok(old(waiting)@[id].1) && final(waiting)@ == old(waiting)@.insert(id,(old(waiting)@[id].0,wake))
        } else { previous == Err(wake) && final(waiting)@ == old(waiting)@ },
))]
pub(super) fn rebind_waiter<W>(
    waiting: &mut BTreeMap<u64, (usize, W)>,
    id: u64,
    mut wake: W,
) -> Result<W, W> {
    let Some(entry) = waiting.get_mut(&id) else {
        return Err(wake);
    };
    std::mem::swap(&mut entry.1, &mut wake);
    Ok(wake)
}

#[cfg_attr(verus_only, verus_spec(ok =>
    requires btree_set_wf(old(served)),
    ensures btree_set_wf(final(served)), ok == old(served)@.contains(id),
        final(served)@ == old(served)@.remove(id),
))]
pub(super) fn claim(served: &mut BTreeSet<u64>, id: u64) -> bool {
    served.remove(&id)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(waiting)), btree_set_wf(old(served)), separate(old(waiting)@, old(served)@),
        *old(free) + units <= usize::MAX,
    ensures btree_map_wf(final(waiting)), btree_set_wf(final(served)), separate(final(waiting)@, final(served)@),
        stopped(final(waiting)@, *final(free)),
        super::served_prefix((old(waiting)@, old(served)@, (*old(free) + units) as usize),
            cut(final(waiting),final(served),*final(free)),out@),
))]
pub(super) fn release<W>(
    waiting: &mut BTreeMap<u64, (usize, W)>,
    served: &mut BTreeSet<u64>,
    free: &mut usize,
    units: usize,
) -> Vec<W> {
    *free += units;
    serve(waiting, served, free)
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
