//! Single SC transitions for scheduler marks. No callback or retry here.
use super::{Bits, Count, SeqCst};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(won =>
    requires worker < 64,
    ensures won == (old(word).value == 0),
        final(word).value == if won { (worker + 1) as usize } else { old(word).value },
))]
pub(super) fn mark_claim(word: &mut Count<'_>, worker: usize) -> bool {
    word.compare_exchange(0, worker + 1, SeqCst, SeqCst).is_ok()
}

#[cfg_attr(verus_only, verus_spec(ensures final(word).value == 0))]
pub(super) fn mark_clear(word: &mut Count<'_>) {
    word.store(0, SeqCst);
}

#[cfg_attr(verus_only, verus_spec(
    requires worker < 64,
    ensures final(word).value == worker + 1,
))]
pub(super) fn mark_rest(word: &mut Count<'_>, worker: usize) {
    word.store(worker + 1, SeqCst);
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures final(word).value == 0,
        out == if old(word).value == 0 { None } else { Some((old(word).value - 1) as usize) },
))]
pub(super) fn mark_take_rest(word: &mut Count<'_>) -> Option<usize> {
    word.swap(0, SeqCst).checked_sub(1)
}

#[cfg_attr(verus_only, verus_spec(
    ensures final(word).value == if old(word).value == usize::MAX { 0int } else { old(word).value + 1 },
))]
pub(super) fn mark_add(word: &mut Count<'_>) {
    word.fetch_add(1, SeqCst);
}

#[cfg_attr(verus_only, verus_spec(
    ensures final(word).value == if old(word).value == 0 { usize::MAX as int } else { old(word).value - 1 },
))]
pub(super) fn mark_sub(word: &mut Count<'_>) {
    word.fetch_sub(1, SeqCst);
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires seen > 0,
    ensures if old(word).value == seen {
        out == Ok(seen) && final(word).value == seen - 1
    } else {
        out == Err(old(word).value) && final(word).value == old(word).value
    },
))]
pub(super) fn mark_try_sub(word: &mut Count<'_>, seen: usize) -> Result<usize, usize> {
    word.compare_exchange(seen, seen - 1, SeqCst, SeqCst)
}

#[cfg_attr(verus_only, verus_spec(
    requires worker < 64,
    ensures final(bits).value == old(bits).value | (1u64 << worker),
))]
pub(super) fn mark_set_bit(bits: &mut Bits<'_>, worker: usize) {
    bits.fetch_or(1 << worker, SeqCst);
}

#[cfg_attr(verus_only, verus_spec(
    requires worker < 64,
    ensures final(bits).value == old(bits).value & !(1u64 << worker),
))]
pub(super) fn mark_clear_bit(bits: &mut Bits<'_>, worker: usize) {
    bits.fetch_and(!(1 << worker), SeqCst);
}
