//! A driver key names a slab slot and the registration that occupied it.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Only a local key is withdrawn on promotion. A closed worker can precede it.
#[cfg_attr(verus_only, verus_spec(out => ensures
    worker ==> !out,
    !worker ==> out == promoted,
))]
pub(crate) fn first_removed(worker: bool, promoted: bool) -> bool {
    !worker && promoted
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) const SLOT_BITS: u32 = 24;
/// Exclude the last number: in the last slot it would encode the bell.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) const NUMBERS: u64 = 0xff_ffff_ffff;

#[cfg_attr(verus_only, verus_spec(out =>
    requires last < NUMBERS,
    ensures out < NUMBERS, out == if last + 1 == NUMBERS { 0 } else { last + 1 },
))]
pub(crate) fn next(last: u64) -> u64 {
    (last + 1) % NUMBERS
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires number < NUMBERS, slot < 0x100_0000,
    ensures out != u64::MAX, out / 0x100_0000 == number, out % 0x100_0000 == slot,
))]
pub(crate) fn encode(number: u64, slot: u32) -> u64 {
    #[cfg(verus_only)]
    proof! {
        assert(((number << 24) | slot as u64) / 0x100_0000 == number
            && ((number << 24) | slot as u64) % 0x100_0000 == slot as u64
            && ((number << 24) | slot as u64) != u64::MAX) by(bit_vector)
            requires number < 0xff_ffff_ffff, slot < 0x100_0000;
    }
    number << SLOT_BITS | u64::from(slot)
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == key % 0x100_0000))]
pub(crate) fn slot(key: u64) -> u32 {
    #[cfg(verus_only)]
    proof! {
        assert(1u64 << 24 == 0x100_0000) by(bit_vector);
        assert(key & 0xff_ffff == key % 0x100_0000) by(bit_vector);
    }
    (key & ((1 << SLOT_BITS) - 1)) as u32
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (number == key / 0x100_0000)))]
pub(crate) fn matches(key: u64, number: u64) -> bool {
    #[cfg(verus_only)]
    proof! { assert(key >> 24 == key / 0x100_0000) by(bit_vector); }
    number == key >> SLOT_BITS
}
