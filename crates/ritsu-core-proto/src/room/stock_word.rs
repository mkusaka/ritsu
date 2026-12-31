//! A cached credit commits only against the word whose low field was checked.
use super::{AcqRel, Acquire, StockWord};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const STOPPED: u64 = 0x8000_0000;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const UNITS: u64 = 0x7fff_ffff;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const RESTART: u64 = !STOPPED;

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() == (word & STOPPED == 0 && word & UNITS > 0),
        out.is_some() ==> out.unwrap() & UNITS == (word & UNITS) - 1
            && out.unwrap() >> 31 == word >> 31,
))]
pub(super) fn debit(word: u64) -> Option<u64> {
    if word & STOPPED != 0 || word & UNITS == 0 {
        return None;
    }
    #[cfg(verus_only)]
    proof! {
        assert(word > 0 && (sub(word, 1) & 0x7fff_ffff) == sub(word & 0x7fff_ffff, 1)
            && sub(word, 1) >> 31 == word >> 31)
            by(bit_vector) requires word & 0x7fff_ffff != 0;
    }
    Some(word - 1)
}

#[cfg_attr(verus_only, verus_spec(out => ensures out >> 32 == word >> 32,
    out & UNITS == 0, (out & STOPPED != 0) == stopped,
))]
pub(super) fn clear(word: u64, stopped: bool) -> u64 {
    let mark = if stopped { STOPPED } else { 0 };
    let new = (word & !0xffff_ffffu64) | mark;
    #[cfg(verus_only)]
    proof! {
        assert(new >> 32 == word >> 32 && new & 0x7fff_ffff == 0
            && new & 0x8000_0000 == mark) by(bit_vector)
            requires mark == 0 || mark == 0x8000_0000,
                new == (word & !0xffff_ffffu64) | mark;
    }
    new
}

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
            &&& next >> 32 == if limit is Some {
                if prev >> 32 == 0xffff_ffff { 0int } else { (prev >> 32) + 1 }
            } else { (prev >> 32) as int }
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
    let prior_stamp = seen >> 32;
    #[cfg(verus_only)]
    proof! {
        assert(prior_stamp <= 0xffff_ffffu64) by(bit_vector) requires prior_stamp == seen >> 32;
    }
    let stamp = match limit {
        Some(limit) if low >= limit => return false,
        Some(_) if prior_stamp == 0xffff_ffff => 0,
        Some(_) => prior_stamp + 1,
        None => prior_stamp,
    };
    let new_low = low + credit;
    let next = (stamp << 32) | new_low;
    #[cfg(verus_only)]
    proof! {
        assert(next & 0x7fff_ffffu64 == new_low && next & 0x8000_0000u64 == 0 && next >> 32 == stamp)
            by(bit_vector) requires next == (stamp << 32) | new_low,
                new_low <= 0x7fff_ffffu64, stamp <= 0xffff_ffffu64;
    }
    word.compare_exchange(seen, next, AcqRel, Acquire).is_ok()
}
