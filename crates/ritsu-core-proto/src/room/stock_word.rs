//! A cached credit commits only against the word whose low field was checked.
use super::{AcqRel, Acquire, StockWord};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const STOPPED: u64 = 0x8000_0000;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const UNITS: u64 = 0x7fff_ffff;
#[cfg_attr(verus_only, verus_verify)]
const RETURN: u64 = 0x1_0000_0000;

#[cfg(verus_only)]
verus! {
pub(super) open spec fn admissible(word: u64, credit: u64, limit: Option<u64>) -> bool {
    &&& word & STOPPED == 0
    &&& (word & UNITS) + credit <= UNITS
    &&& match limit { Some(limit) => word & UNITS < limit, None => true }
}
}

/// A failed attempt transfers nothing; put the units in the room under its lock.
/// Returns count only when they enter this word rather than the central room.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (old(word).sample == old(word).value && admissible(old(word).sample, credit, limit)),
        if out {
            let prev = old(word).value;
            let next = final(word).value;
            &&& next & UNITS == (prev & UNITS) + credit
            &&& next & STOPPED == prev & STOPPED
            &&& next >> 32 == if limit is Some { add((prev >> 32) as u32, 1) as u64 } else { prev >> 32 }
        } else {
            final(word).value == old(word).value
        },
))]
pub(super) fn cache_credit(word: &mut StockWord<'_>, credit: u64, limit: Option<u64>) -> bool {
    let seen = word.load(Acquire);
    let low = seen & UNITS;
    #[cfg(verus_only)]
    proof! { assert(low <= 0x7fff_ffffu64) by(bit_vector) requires low == seen & 0x7fff_ffffu64; }
    if seen & STOPPED != 0 || credit > UNITS - low {
        return false;
    }
    let stamp = match limit {
        Some(limit) if low >= limit => return false,
        Some(_) => RETURN,
        None => 0,
    };
    // Mask the upper field explicitly: the return stamp may wrap, not the units.
    let new_low = low + credit;
    let next = (seen.wrapping_add(stamp) & !UNITS) | new_low;
    #[cfg(verus_only)]
    proof! {
        assert(next & 0x7fff_ffffu64 == new_low) by(bit_vector)
            requires next == (add(seen, stamp) & !0x7fff_ffffu64) | new_low, new_low <= 0x7fff_ffffu64;
        assert(next & 0x8000_0000u64 == seen & 0x8000_0000u64) by(bit_vector)
            requires next == (add(seen, stamp) & !0x7fff_ffffu64) | new_low,
                new_low <= 0x7fff_ffffu64, stamp == 0 || stamp == 0x1_0000_0000u64;
        assert(next >> 32 == add((seen >> 32) as u32, (stamp >> 32) as u32) as u64) by(bit_vector)
            requires next == (add(seen, stamp) & !0x7fff_ffffu64) | new_low,
                new_low <= 0x7fff_ffffu64, stamp == 0 || stamp == 0x1_0000_0000u64;
    }
    word.compare_exchange(seen, next, AcqRel, Acquire).is_ok()
}
