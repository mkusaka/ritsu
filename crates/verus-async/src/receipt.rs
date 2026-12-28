//! Withdrawable join ownership, distinct from a worker's completion right.
//!
//! A pending observation must retain the right to withdraw. Observing a completed result
//! retires that right without entering the control lock again.
use super::join::Slot;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Decide whether the worker can keep its registered waker. `Some(true)`
/// keeps it, `Some(false)` skips the poll after cancellation, and None requires
/// a new waker.
#[cfg_attr(verus_only, verus_spec(out => ensures match *worker {
    None => out == Some(false),
    Some(Some(_)) => out == (if same { Some(true) } else { None }),
    _ => out.is_none(),
}))]
pub fn worker_plan<W>(worker: &Option<Option<W>>, same: bool) -> Option<bool> {
    match worker {
        None => Some(false),
        Some(Some(_)) if same => Some(true),
        _ => None,
    }
}

/// Decide how to register an observer. Returns whether to keep the current
/// registration and whether to clone a waker and check again.
#[cfg_attr(verus_only, verus_spec(out => ensures match *slot {
    Slot::Waiting(Some(_)) => out == (same, !same),
    Slot::Waiting(None) => out == (false, true),
    _ => out == (false, false),
}))]
pub fn registration_plan<R, W>(slot: &Slot<R, W>, same: bool) -> (bool, bool) {
    match slot {
        Slot::Waiting(Some(_)) => (same, !same),
        Slot::Waiting(None) => (false, true),
        _ => (false, false),
    }
}

/// Take the handle once the observed slot is no longer waiting.
#[cfg_attr(verus_only, verus_spec(out => ensures match *observed {
    Slot::Waiting(_) => out.is_none() && *final(handle) == *old(handle),
    _ => out == *old(handle) && final(handle).is_none(),
}))]
pub fn release_receipt<H, R, W>(handle: &mut Option<H>, observed: &Slot<R, W>) -> Option<H> {
    match observed {
        Slot::Waiting(_) => None,
        Slot::Finished(_) | Slot::Taken => handle.take(),
    }
}
