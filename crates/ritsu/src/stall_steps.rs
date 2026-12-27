//! The time limit for completions that make no progress.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Time left before the ring counts as stalled, or None if it does now.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.is_none() <==> elapsed >= limit,
        out.is_some() ==> 0<out.unwrap() && out.unwrap() + elapsed == limit,
))]
pub fn stall_remaining(limit: u64, elapsed: u64) -> Option<u64> {
    if elapsed >= limit {
        None
    } else {
        Some(limit - elapsed)
    }
}

/// Whether completions arrived but some are still missing, so that the limit
/// starts again.
#[cfg_attr(verus_only, verus_spec(out => ensures out <==> 0<after<before))]
pub fn reset_after_progress(before: usize, after: usize) -> bool {
    after != 0 && after < before
}
