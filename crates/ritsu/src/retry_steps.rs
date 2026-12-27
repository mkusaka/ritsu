//! Cancellation retry rules under the channel lock.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Closed queues let both roles observe termination. Otherwise a writer
/// needs a free slot and a reader needs an item.
#[cfg_attr(verus_only, verus_spec(out => ensures
    out == (closed || if writer { used < limit } else { used > 0 }),
))]
pub(super) fn retry_ready(writer: bool, closed: bool, used: usize, limit: usize) -> bool {
    closed || if writer { used < limit } else { used != 0 }
}

/// A selected operation may owe a peer its turn. A removed registration
/// was still asleep and has no retry to transfer.
#[cfg_attr(verus_only, verus_spec(send => ensures send == (ready && !removed)))]
pub(super) fn transfer_retry(removed: bool, ready: bool) -> bool {
    !removed && ready
}
