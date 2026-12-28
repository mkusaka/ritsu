//! Outstanding operations in a single-owner batch.
use super::claim_batch;
#[cfg(verus_only)]
use super::{no_hidden, remaining, subtract_claim};
#[cfg(verus_only)]
use vstd::prelude::*;

// Inverse of a successful debit. A live predecessor cannot be overwritten.
#[cfg_attr(verus_only, verus_spec(
    requires index < old(slots).len() <= 256, old(slots)@[index as int].is_none(), *old(left) < 256,
    ensures final(slots)@ == old(slots)@.update(index as int, Some(job)),
        final(journal)@ == old(journal)@.push(index as u8), *final(left) == *old(left) + 1,
))]
pub(crate) fn install<T>(
    slots: &mut [Option<T>],
    index: usize,
    job: T,
    left: &mut usize,
    journal: &mut Vec<u8>,
) {
    assert!(slots[index].is_none());
    slots[index] = Some(job);
    *left += 1;
    journal.push(index as u8);
}

// The kernel consumes in SQ order, not slot order. Never release a slot
// absent from the unentered suffix of this wave's publication journal.
#[cfg_attr(verus_only, verus_spec(
    requires pending <= journal.len(),
        forall|k:int| 0 <= k < journal.len() ==> (#[trigger] journal@[k]) < old(slots).len(),
        forall|x:T| #[trigger] release.requires((x,)),
    ensures final(slots).len() == old(slots).len(),
        forall|j:int| 0 <= j < final(slots).len() ==>
            #[trigger] final(slots)@[j] == if exists|k:int| journal.len() - pending <= k < journal.len() && (#[trigger] journal@[k]) == j { None } else { old(slots)@[j] },
))]
pub(crate) fn withdraw_pending<T, F: Fn(T)>(
    slots: &mut [Option<T>],
    journal: &[u8],
    pending: usize,
    release: F,
) {
    let mut i = journal.len() - pending;
    #[cfg_attr(verus_only, verus_spec(
        invariant journal.len() - pending <= i <= journal.len(),
            slots.len() == old(slots).len(),
            forall|k:int| 0 <= k < journal.len() ==> (#[trigger] journal@[k]) < slots.len(),
            forall|x:T| #[trigger] release.requires((x,)),
            forall|j:int| 0 <= j < slots.len() ==>
                #[trigger] slots@[j] == if exists|k:int| journal.len() - pending <= k < i && (#[trigger] journal@[k]) == j { None } else { old(slots)@[j] },
        decreases journal.len() - i,
    ))]
    while i < journal.len() {
        let index = journal[i] as usize;
        if let Some(value) = slots[index].take() {
            release(value);
        }
        i += 1;
    }
}

// Only a claim of a live slot consumes credit. A duplicate or stale
// completion leaves the batch count unchanged.
#[cfg_attr(verus_only, verus_spec(out =>
    requires item.is_some() ==> *old(left) > 0,
    ensures out == item,
        *final(left) as int + (if out.is_some() { 1int } else { 0int }) == *old(left),
))]
pub(crate) fn debit<T>(item: Option<T>, left: &mut usize) -> Option<T> {
    let value = item?;
    *left -= 1;
    Some(value)
}

// Claims and outstanding credits are updated together before any callback.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(left) == remaining(old(batch)@, old(batch)@.len()),
        forall|x: &T| #[trigger] tag.requires((x,)),
    ensures *final(left) == remaining(final(batch)@, final(batch)@.len()),
        *final(left) as int + (if out.is_some() { 1int } else { 0int }) == *old(left),
        *final(left) == 0 <==> forall|j: int| 0 <= j < final(batch).len()
            ==> (#[trigger] final(batch)@[j]).is_none(),
    ({
        let i = token as int % 256;
        if i < old(batch).len() && old(batch)@[i].is_some() {
            exists|full: u64| {
                &&& #[trigger] tag.ensures((&old(batch)@[i].unwrap(),), full)
                &&& out == if full == token { old(batch)@[i] } else { None }
                &&& final(batch)@ =~= if full == token { old(batch)@.update(i, None) } else { old(batch)@ }
            }
        } else {
            out.is_none() && final(batch)@ == old(batch)@
        }
    }),
))]
pub(crate) fn claim_active<T, F: Fn(&T) -> u64>(
    batch: &mut [Option<T>],
    token: u64,
    tag: F,
    left: &mut usize,
) -> Option<T> {
    let item = claim_batch(batch, token, tag);
    #[cfg(verus_only)]
    proof! {
        if item.is_some() {
            let i = token as int % 256;
            subtract_claim(old(batch)@, i, old(batch)@.len());
        }
        no_hidden(batch@, batch@.len());
    }
    debit(item, left)
}
