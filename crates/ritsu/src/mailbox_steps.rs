//! Payload slots share the inline ticket word's mutex.
#[cfg(verus_only)]
use super::full;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Return the first empty cell, or None if every ticket is in use.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.is_some() == (full(slots@) < 7),
        out.is_some() ==> out.unwrap() < 7 && slots@[out.unwrap() as int].is_none(),
        out.is_none() ==> full(slots@) == 7,
        out.is_some() ==> forall|k:int| 0 <= k < out.unwrap() ==> #[trigger] slots@[k].is_some(),
))]
pub(super) fn vacancy<T>(slots: &[Option<T>; 7]) -> Option<u8> {
    if slots[0].is_none() {
        Some(0)
    } else if slots[1].is_none() {
        Some(1)
    } else if slots[2].is_none() {
        Some(2)
    } else if slots[3].is_none() {
        Some(3)
    } else if slots[4].is_none() {
        Some(4)
    } else if slots[5].is_none() {
        Some(5)
    } else if slots[6].is_none() {
        Some(6)
    } else {
        None
    }
}

/// Publish a payload at a vacant ticket.
#[cfg_attr(verus_only, verus_spec(
    requires id < 7, old(slots)@[id as int].is_none(),
    ensures final(slots)@ == old(slots)@.update(id as int, Some(value)),
))]
pub(super) fn install<T>(slots: &mut [Option<T>; 7], id: u8, value: T) {
    slots[id as usize] = Some(value);
}

/// Detach the entire payload array for destruction after unlocking.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out == *old(slots),
        full(final(slots)@) == 0,
        forall|k:int| 0 <= k < 7 ==> #[trigger] final(slots)@[k].is_none(),
))]
pub(super) fn retire<T>(slots: &mut [Option<T>; 7]) -> [Option<T>; 7] {
    let mut copy = [None, None, None, None, None, None, None];
    std::mem::swap(slots, &mut copy);
    copy
}

/// Take the payload identified by a dequeued ticket.
#[cfg_attr(verus_only, verus_spec(out =>
    requires id < 7, old(slots)@[id as int].is_some(),
    ensures
        final(slots)@ == old(slots)@.update(id as int, None),
        old(slots)@[id as int] == Some(out),
))]
pub(super) fn reclaim<T>(slots: &mut [Option<T>; 7], id: u8) -> T {
    slots[id as usize].take().unwrap()
}
