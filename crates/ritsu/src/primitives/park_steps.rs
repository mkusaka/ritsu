//! Only the parking owner consumes a token. Its initial wrapping
//! subtraction maps SIGNAL to IDLE and IDLE to WAITING.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const IDLE: u8 = 0;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const SIGNAL: u8 = 1;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const WAITING: u8 = u8::MAX;

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (previous == SIGNAL),
))]
pub(super) fn consumed(previous: u8) -> bool {
    previous == SIGNAL
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (previous == WAITING),
))]
pub(super) fn must_notify(previous: u8) -> bool {
    previous == WAITING
}
