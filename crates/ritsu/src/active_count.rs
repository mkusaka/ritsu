//! Outstanding operations in a single-owner batch.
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
