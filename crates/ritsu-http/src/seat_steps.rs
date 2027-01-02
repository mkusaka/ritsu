//! The count of a listening server: which open sockets hold a place. The caller
//! holds the lock of what a step changes. The limit of an address is the pool's
//! `reserve`; proofs/seats.rs composes both.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Keep the permit of an admitted socket until its release. Without a release
/// the address is at its limit: nothing changes, and the permit returns to the
/// semaphore as it drops.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == release,
        release.is_some() ==> final(seats)@ == old(seats)@.push(permit),
        release.is_none() ==> final(seats)@ == old(seats)@,
))]
pub(super) fn seat<P, R>(seats: &mut Vec<P>, permit: P, release: Option<R>) -> Option<R> {
    if release.is_some() {
        seats.push(permit);
    }
    release
}

/// The permit that one closed socket gives back. Permits are alike.
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(seats)@.len() > 0,
    ensures out.is_some(), final(seats)@ == old(seats)@.drop_last(),
))]
pub(super) fn unseat<P>(seats: &mut Vec<P>) -> Option<P> {
    seats.pop()
}

/// Whether an address has no socket left, so that its entry goes.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (count == 0)))]
pub(super) fn vacant(count: usize) -> bool {
    count == 0
}

/// What one refused connection adds to the count of refusals, its only effect.
#[cfg_attr(verus_only, verus_spec(out => ensures out == 1))]
pub(super) fn refusal() -> u64 {
    1
}
