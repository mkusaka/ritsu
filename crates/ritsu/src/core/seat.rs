//! One worker's wait token and the destination written before parking.
use super::{AtomicBool, AtomicU8, SeqCst, EMPTY, PARKED};
#[cfg(verus_only)]
use vstd::prelude::*;

#[repr(align(128))]
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Seat {
    pub(super) token: AtomicU8,
    pub(super) in_queue: AtomicBool,
}

#[cfg_attr(verus_only, verus_verify)]
impl Seat {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.token.value == 0, !out.in_queue.value))]
    pub(super) fn new() -> Self {
        Self {
            token: AtomicU8::new(EMPTY),
            in_queue: AtomicBool::new(false),
        }
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(out => requires worker < seats@.len(), ensures *out == seats@[worker as int]))]
    pub(super) fn at(seats: &[Self], worker: usize) -> &Self {
        &seats[worker]
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(out => requires worker < seats@.len(),
        ensures out == (seats@[worker as int].token.value == 1)))]
    pub(super) fn parked(seats: &[Self], worker: usize) -> bool {
        Self::at(seats, worker).token.load(SeqCst) == PARKED
    }
}
