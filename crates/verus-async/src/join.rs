//! Single-owner join transitions. Waker callbacks are the caller's responsibility.
//!
//! Displaced values go back to the caller, so that it can release its borrow
//! before running callbacks.
#[cfg(verus_only)]
use vstd::prelude::*;

/// The result of a task together with the waker of its observer.
#[cfg_attr(verus_only, verus_verify)]
pub enum Slot<R, W> {
    /// No result yet, with the registered observer if any.
    Waiting(Option<W>),
    /// The result is available and has not been taken.
    Finished(R),
    /// The result was taken or the observer withdrew.
    Taken,
}

/// Publish a result and return the observer to wake. Returns the result if
/// one was already published or the observer withdrew.
#[cfg_attr(verus_only, verus_spec(out => ensures match *old(slot) {
    Slot::Waiting(waiter) => *final(slot) == Slot::<R, W>::Finished(result) && out == Ok::<_, R>(waiter),
    _ => *final(slot) == *old(slot) && out == Err::<Option<W>, _>(result),
}))]
pub fn finish<R, W>(slot: &mut Slot<R, W>, result: R) -> Result<Option<W>, R> {
    match slot {
        Slot::Waiting(current) => {
            let mut waiter = None;
            std::mem::swap(current, &mut waiter);
            *slot = Slot::Finished(result);
            Ok(waiter)
        }
        _ => Err(result),
    }
}

/// Remove and return the registered observer, keeping any result.
#[cfg_attr(verus_only, verus_spec(out => ensures match *old(slot) {
    Slot::Waiting(waiter) => *final(slot) == Slot::<R, W>::Waiting(None) && out == waiter,
    _ => *final(slot) == *old(slot) && out.is_none(),
}))]
pub fn unregister<R, W>(slot: &mut Slot<R, W>) -> Option<W> {
    let mut previous = None;
    if let Slot::Waiting(current) = slot {
        std::mem::swap(current, &mut previous);
    }
    previous
}

/// Take a finished result, or register `next` while waiting. Returns the
/// previous slot and an observer that was not registered.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.0 == *old(slot),
        match *old(slot) {
            Slot::Waiting(_) => *final(slot) == Slot::<R, W>::Waiting(next) && out.1.is_none(),
            _ => *final(slot) == Slot::<R, W>::Taken && out.1 == next,
        },
))]
pub fn observe<R, W>(slot: &mut Slot<R, W>, next: Option<W>) -> (Slot<R, W>, Option<W>) {
    let mut previous = Slot::Taken;
    std::mem::swap(slot, &mut previous);
    match previous {
        Slot::Waiting(_) => {
            *slot = Slot::Waiting(next);
            (previous, None)
        }
        _ => (previous, next),
    }
}
