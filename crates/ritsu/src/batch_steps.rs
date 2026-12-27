//! Batch receiving for the FIFO channels.
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Move the whole queue into `out`, if `out` is empty and a value is ready.
/// Returns whether it did.
#[cfg_attr(verus_only, verus_spec(ok =>
    ensures
        ok <==> old(out)@.len() == 0 && old(queue)@.len() > 0,
        ok ==> final(out)@ == old(queue)@ && final(queue)@.len() == 0,
        !ok ==> final(out)@ == old(out)@ && final(queue)@ == old(queue)@,
))]
pub fn detach_batch<T>(queue: &mut VecDeque<T>, out: &mut VecDeque<T>) -> bool {
    let free = out.len();
    let ready = queue.len();
    if free != 0 || ready == 0 {
        return false;
    }
    std::mem::swap(queue, out);
    true
}
