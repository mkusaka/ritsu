//! The states of a single-use slot, shared by every one-shot handoff.
//!
//! Each function runs under the lock that owns the slot. They return displaced
//! values, so that callers can drop them after unlocking. Verus reads this file
//! as an ordinary module. The contracts vanish from every other build.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub enum Slot<T> {
    Empty,
    Full(T),
    Closed,
}

/// Why a take returned no value.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, PartialEq, Eq)]
pub enum TryTakeError {
    /// The publisher may still commit a value.
    Empty,
    /// The publisher abandoned the slot or the result was already taken.
    Closed,
}

/// Commit a value to an empty slot, or give it back.
#[cfg_attr(verus_only, verus_spec(out => ensures match *old(slot) {
    Slot::Empty => *final(slot) == Slot::Full(value) && out == Ok::<(), T>(()),
    _ => *final(slot) == *old(slot) && out == Err::<(), T>(value),
}))]
pub fn publish<T>(slot: &mut Slot<T>, value: T) -> Result<(), T> {
    match slot {
        Slot::Empty => {
            *slot = Slot::Full(value);
            Ok(())
        }
        _ => Err(value),
    }
}

/// Take a committed value and close the slot. An empty slot stays open.
#[cfg_attr(verus_only, verus_spec(out => ensures match *old(slot) {
    Slot::Empty => *final(slot) == *old(slot) && out == Err::<T, _>(TryTakeError::Empty),
    Slot::Full(value) => *final(slot) == Slot::<T>::Closed && out == Ok::<T, TryTakeError>(value),
    Slot::Closed => *final(slot) == *old(slot) && out == Err::<T, _>(TryTakeError::Closed),
}))]
pub fn take<T>(slot: &mut Slot<T>) -> Result<T, TryTakeError> {
    match close(slot) {
        Slot::Empty => {
            *slot = Slot::Empty;
            Err(TryTakeError::Empty)
        }
        Slot::Full(value) => Ok(value),
        Slot::Closed => Err(TryTakeError::Closed),
    }
}

/// Close the slot and return its previous state.
#[cfg_attr(verus_only, verus_spec(out => ensures *final(slot) == Slot::<T>::Closed, out == *old(slot)))]
pub fn close<T>(slot: &mut Slot<T>) -> Slot<T> {
    let mut previous = Slot::Closed;
    std::mem::swap(slot, &mut previous);
    previous
}
