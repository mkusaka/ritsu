//! Begin one writer chain per full-to-writable transition under the queue lock.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Called after removing a value, with the occupancy before the removal.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (before == limit)))]
pub(super) fn start_writer(before: usize, limit: usize) -> bool {
    before == limit
}

/// Only a selected writer may continue the chain after committing a value.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (after < limit && waited)))]
pub(super) fn pass_writer(waited: bool, after: usize, limit: usize) -> bool {
    waited && after < limit
}
