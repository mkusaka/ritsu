//! Closing a FIFO.
//!
//! A graceful close leaves accepted values for draining. When the last receiver
//! is dropped, it must detach every remaining value, even after an earlier close.
use super::seal;
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Close the queue. Returns whether this call closed it, and the values to drop
/// after unlocking if `discard` is set.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        *final(closed),
        out.0 == !*old(closed),
        if discard {
            out.1.is_some() && out.1.unwrap()@ == old(queue)@ && final(queue)@.len() == 0
        } else {
            out.1.is_none() && final(queue)@ == old(queue)@
        },
))]
pub fn close_fifo<T>(
    queue: &mut VecDeque<T>,
    closed: &mut bool,
    discard: bool,
) -> (bool, Option<VecDeque<T>>) {
    let changed = seal(closed);
    if discard {
        let mut retired = VecDeque::new();
        std::mem::swap(queue, &mut retired);
        (changed, Some(retired))
    } else {
        (changed, None)
    }
}
