//! FIFO completion announcements with one cancellation-safe parent waiter.
//!
//! Ready keys and a single parent subscription share one serialized state.
//! Displaced observers are always returned for callbacks outside the guard.
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Append a finished key and return the parent waker to notify.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures final(queue)@ == old(queue)@.push(key), out == *old(waiter), final(waiter).is_none()))]
pub fn publish<K, W>(queue: &mut VecDeque<K>, waiter: &mut Option<W>, key: K) -> Option<W> {
    queue.push_back(key);
    waiter.take()
}

/// Take the oldest finished key.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures if old(queue)@.len() == 0 { out.is_none() && final(queue)@ == old(queue)@ }
        else { out == Some(old(queue)@[0]) && final(queue)@ == old(queue)@.subrange(1, old(queue)@.len() as int) }))]
pub fn take_ready<K>(queue: &mut VecDeque<K>) -> Option<K> {
    queue.pop_front()
}

/// Take the oldest finished key, or register `next` if there is none.
/// Returns the key and a waker that was displaced or not needed.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures if old(queue)@.len() == 0 {
        out == (None::<K>, *old(waiter)) && *final(waiter) == Some(next) && final(queue)@ == old(queue)@
    } else {
        out == (Some(old(queue)@[0]), Some(next)) && *final(waiter) == *old(waiter)
            && final(queue)@ == old(queue)@.subrange(1, old(queue)@.len() as int)
    }))]
pub fn select<K, W>(
    queue: &mut VecDeque<K>,
    waiter: &mut Option<W>,
    next: W,
) -> (Option<K>, Option<W>) {
    match take_ready(queue) {
        Some(key) => (Some(key), Some(next)),
        None => {
            let mut retired = Some(next);
            std::mem::swap(waiter, &mut retired);
            (None, retired)
        }
    }
}
