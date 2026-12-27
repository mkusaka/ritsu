//! Reservation arithmetic shared by the driver, Loom and Verus.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (1 <= slots <= 256),
))]
pub(crate) fn valid_depth(slots: usize) -> bool {
    slots != 0 && slots <= 256
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (0 < n <= *old(free)),
        *final(free) + (if out { n as int } else { 0 }) == *old(free),
))]
pub(crate) fn take_slots(free: &mut usize, n: usize) -> bool {
    if n == 0 || n > *free {
        return false;
    }
    *free -= n;
    true
}

#[cfg_attr(verus_only, verus_spec(
    requires *old(free) + n <= usize::MAX,
    ensures *final(free) == *old(free) + n,
))]
pub(crate) fn refund_slots(free: &mut usize, n: usize) {
    *free += n;
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures if exited && pending == 0 {
        out == *old(charge) && final(charge).is_none()
    } else {
        out.is_none() && *final(charge) == *old(charge)
    },
))]
fn release_charge<T>(charge: &mut Option<T>, exited: bool, pending: usize) -> Option<T> {
    if exited && pending == 0 {
        charge.take()
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires exited && (reported.is_none() || reported == Some(0)) && old(charge).is_some()
        ==> refund.requires((old(charge).unwrap(),)),
    ensures if exited && (reported.is_none() || reported == Some(0)) && old(charge).is_some() {
        final(charge).is_none() && out.is_some()
            && refund.ensures((old(charge).unwrap(),),out.unwrap())
    } else {
        out.is_none() && *final(charge) == *old(charge)
    },
))]
pub(crate) fn settle_charge<T, R, F: FnOnce(T) -> R>(
    charge: &mut Option<T>,
    exited: bool,
    reported: Option<usize>,
    refund: F,
) -> Option<R> {
    let pending = reported.unwrap_or(0);
    release_charge(charge, exited, pending).map(refund)
}
