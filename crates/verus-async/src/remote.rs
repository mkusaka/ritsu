//! Worker registration and paired inbox accounting at serialized action boundaries.
//!
//! Paired with [`Slot`] under one lock. The outer option means that the worker registration is
//! open. Displaced objects are returned, including unused wakers.
use super::join::{finish, Slot};
#[cfg(verus_only)]
use vstd::prelude::*;

/// Register a worker waker. Returns false with the unused waker if the
/// registration is closed, otherwise true with the displaced waker.
#[cfg_attr(verus_only, verus_spec(out => ensures match *old(worker) {
    Some(previous) => out == (true, previous) && *final(worker) == Some(Some(wake)),
    None => out == (false, Some(wake)) && final(worker).is_none(),
}))]
pub fn arm<W>(worker: &mut Option<Option<W>>, wake: W) -> (bool, Option<W>) {
    match worker {
        Some(slot) => {
            let mut previous = Some(wake);
            std::mem::swap(slot, &mut previous);
            (true, previous)
        }
        None => (false, Some(wake)),
    }
}

/// Close the registration and return the stored waker.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures final(worker).is_none(), out == match *old(worker) { Some(wake) => wake, None => None }))]
pub fn disarm<W>(worker: &mut Option<Option<W>>) -> Option<W> {
    worker.take().unwrap_or(None)
}

/// Take the slot's contents and leave it as taken.
#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(result), *final(result) == Slot::<R, W>::Taken))]
pub fn withdraw<R, W>(result: &mut Slot<R, W>) -> Slot<R, W> {
    let mut previous = Slot::Taken;
    std::mem::swap(result, &mut previous);
    previous
}

/// Withdraw the join and capture the worker signal under the same lock.
#[cfg_attr(verus_only, verus_spec(out => ensures
    final(worker).is_none(), *final(slot) == Slot::<R, W>::Taken,
    out.0 == match *old(worker) { Some(wake) => wake, None => None },
    out.1 == *old(slot)))]
pub fn withdraw_pair<B, R, W>(
    worker: &mut Option<Option<B>>,
    slot: &mut Slot<R, W>,
) -> (Option<B>, Slot<R, W>) {
    (disarm(worker), withdraw(slot))
}

/// Retire the worker signal before publishing. Return callbacks
/// or rejected values for processing after releasing the lock.
#[cfg_attr(verus_only, verus_spec(out => ensures
    final(worker).is_none(),
    out.0 == match *old(worker) { Some(wake) => wake, None => None },
    match *old(slot) {
        Slot::Waiting(waiter) => *final(slot) == Slot::<R, W>::Finished(value) && out.1 == Ok::<Option<W>, R>(waiter),
        _ => *final(slot) == *old(slot) && out.1 == Err::<Option<W>, R>(value),
    }))]
pub fn resolve_pair<B, R, W>(
    worker: &mut Option<Option<B>>,
    slot: &mut Slot<R, W>,
    value: R,
) -> (Option<B>, Result<Option<W>, R>) {
    (disarm(worker), finish(slot, value))
}

/// Move one unit of live-task accounting between workers. The source must be
/// positive and the destination must not overflow.
#[cfg_attr(verus_only, verus_spec(
    requires *old(source) > 0, *old(destination) < usize::MAX,
    ensures *final(source) + 1 == *old(source), *final(destination) == *old(destination) + 1))]
pub fn transfer_live(source: &mut usize, destination: &mut usize) {
    *source -= 1;
    *destination += 1;
}

/// Release one live task. Returns true if the worker was at capacity and
/// should look for more work.
#[cfg_attr(verus_only, verus_spec(rescan =>
    requires *old(live) > 0,
    ensures *final(live) + 1 == *old(live), rescan == (capacity == Some(*old(live)))))]
pub fn release_live(live: &mut usize, capacity: Option<usize>) -> bool {
    let rescan = match capacity {
        Some(n) => n == *live,
        None => false,
    };
    *live -= 1;
    rescan
}
