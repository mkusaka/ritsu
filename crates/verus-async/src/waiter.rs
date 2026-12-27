//! Registration and notification transfer for a single waiting observer.
//!
//! Displaced observers go back to the caller, so that arbitrary user code runs
//! outside the lock.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Store an observer and return the one it displaces.
#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(cell), *final(cell) == Some(observer)))]
pub fn register<W>(cell: &mut Option<W>, observer: W) -> Option<W> {
    let mut old = Some(observer);
    std::mem::swap(cell, &mut old);
    old
}

/// Remove and return the stored observer.
#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(cell), final(cell).is_none()))]
pub fn claim<W>(cell: &mut Option<W>) -> Option<W> {
    let mut old = None;
    std::mem::swap(cell, &mut old);
    old
}
