//! Outstanding operations in a single-owner batch.
use super::claim_batch;
#[cfg(verus_only)]
use super::{no_hidden, remaining, subtract_claim};
#[cfg(verus_only)]
use vstd::prelude::*;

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
