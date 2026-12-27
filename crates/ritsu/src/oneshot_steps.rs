//! The critical sections of the one-shot channel.
//!
//! The slot and the waiting observer share one mutex. Returned payloads and
//! observers must outlive that lock before any destructor or callback runs.
use super::{claim, close, publish, register, take, Slot, TryTakeError};
#[cfg(verus_only)]
use vstd::prelude::*;

/// Send a value. Returns the observer to wake.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        match *old(slot) {
            Slot::Empty => *final(slot) == Slot::Full(value) && out.0 == Ok::<(), T>(()),
            _ => *final(slot) == *old(slot) && out.0 == Err::<(), T>(value),
        },
        out.1 == *old(waiting),
        final(waiting).is_none(),
))]
pub fn complete<T, W>(
    slot: &mut Slot<T>,
    waiting: &mut Option<W>,
    value: T,
) -> (Result<(), T>, Option<W>) {
    let result = publish(slot, value);
    (result, claim(waiting))
}

/// Withdraw one side. Returns the unread value and the observer.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out == (*old(slot), *old(waiting)),
        *final(slot) == Slot::<T>::Closed,
        final(waiting).is_none(),
))]
pub fn retire<T, W>(slot: &mut Slot<T>, waiting: &mut Option<W>) -> (Slot<T>, Option<W>) {
    let old = close(slot);
    (old, claim(waiting))
}

/// Take the value, or leave `next` registered if the slot is still empty.
/// Returns the displaced observer, then `next` if it was not needed.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        match *old(slot) {
            Slot::Empty => {
                &&& *final(slot) == *old(slot) && out.0 == Err::<T, _>(TryTakeError::Empty)
                &&& *final(waiting) == Some(next) && out.2.is_none()
            },
            Slot::Full(value) => out.0 == Ok::<T, TryTakeError>(value),
            Slot::Closed => out.0 == Err::<T, _>(TryTakeError::Closed),
        },
        *old(slot) != Slot::<T>::Empty ==> {
            &&& *final(slot) == Slot::<T>::Closed
            &&& final(waiting).is_none() && out.2 == Some(next)
        },
        out.1 == *old(waiting),
))]
pub fn poll_once<T, W>(
    slot: &mut Slot<T>,
    waiting: &mut Option<W>,
    next: W,
) -> (Result<T, TryTakeError>, Option<W>, Option<W>) {
    let prior = register(waiting, next);
    let result = take(slot);
    let cleanup = if matches!(result, Err(TryTakeError::Empty)) {
        None
    } else {
        claim(waiting)
    };
    (result, prior, cleanup)
}
