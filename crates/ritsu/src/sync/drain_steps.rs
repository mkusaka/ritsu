//! The base reference remains counted while the writer owns it.
//! Physical reader release precedes the count update.
use super::lock_steps::{exclusive, withdraw};
use super::waiter::{claim, register};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(
    requires *old(references) < usize::MAX,
    ensures *final(references) == *old(references) + 1,
))]
pub(super) fn add_reader(references: &mut usize) {
    assert!(*references < usize::MAX);
    *references += 1;
}

/// Transfer the waiting writer only when the last reader reports.
#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(references) > 1,
    ensures
        *final(references) + 1 == *old(references),
        if *final(references) == 1 { out == *old(waiting) && final(waiting).is_none() }
        else { out.is_none() && *final(waiting) == *old(waiting) },
))]
pub(super) fn finish_reader<W>(references: &mut usize, waiting: &mut Option<W>) -> Option<W> {
    assert!(*references > 1);
    *references -= 1;
    if exclusive(*references) {
        claim(waiting)
    } else {
        None
    }
}

/// The turnstile allows one writer to register while readers drain.
#[cfg_attr(verus_only, verus_spec(out =>
    requires references >= 1, references == 1 ==> old(waiting).is_none(),
    ensures
        out.0 == (references == 1),
        if out.0 { out.1 == Some(next) && final(waiting).is_none() }
        else { out.1 == *old(waiting) && *final(waiting) == Some(next) },
))]
pub(super) fn wait_writer<W>(
    references: usize,
    waiting: &mut Option<W>,
    next: W,
) -> (bool, Option<W>) {
    if exclusive(references) {
        (true, Some(next))
    } else {
        (false, register(waiting, next))
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires references >= 1,
    ensures
        if references == 1 { out == *old(slot) && final(slot).is_none() }
        else { out.is_none() && *final(slot) == *old(slot) },
))]
pub(super) fn reserve<T>(slot: &mut Option<T>, references: usize) -> Option<T> {
    if exclusive(references) {
        withdraw(slot)
    } else {
        None
    }
}
