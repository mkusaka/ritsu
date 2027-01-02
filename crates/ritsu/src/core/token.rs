//! One atomic step per call. Only the worker parks or takes; anyone can set.
use super::{Bits, SeqCst, Word};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const EMPTY: u8 = 0;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const PARKED: u8 = 1;
#[cfg_attr(verus_only, verus_verify)]
const NOTIFIED: u8 = 2;

#[cfg_attr(verus_only, verus_spec(
    requires worker < 64,
    ensures final(bits).value == old(bits).value | (1u64 << worker),
))]
pub(super) fn arm(bits: &mut Bits<'_>, worker: usize) {
    bits.fetch_or(1 << worker, SeqCst);
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires worker < 64,
    ensures out == (old(bits).value & (1u64 << worker) != 0),
        final(bits).value == old(bits).value & !(1u64 << worker),
))]
pub(super) fn claim(bits: &mut Bits<'_>, worker: usize) -> bool {
    bits.fetch_and(!(1 << worker), SeqCst) & (1 << worker) != 0
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires worker < 64,
    ensures out == (bits.value & (1u64 << worker) != 0),
))]
pub(super) fn sees(bits: Bits<'_>, worker: usize) -> bool {
    bits.load(SeqCst) & (1 << worker) != 0
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (old(word).value == 0),
        final(word).value == if out { 1u8 } else { old(word).value },
))]
pub(super) fn try_park(word: &mut Word<'_>) -> bool {
    word.compare_exchange(EMPTY, PARKED, SeqCst, SeqCst).is_ok()
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (old(word).value == 2), final(word).value == 0,
))]
pub(super) fn take(word: &mut Word<'_>) -> bool {
    word.swap(EMPTY, SeqCst) == NOTIFIED
}

#[cfg_attr(verus_only, verus_spec(ring =>
    ensures ring == (old(word).value == 1), final(word).value == 2,
))]
pub(super) fn set(word: &mut Word<'_>) -> bool {
    word.swap(NOTIFIED, SeqCst) == PARKED
}
