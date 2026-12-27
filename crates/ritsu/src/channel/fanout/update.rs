//! Watch publication decisions under the history lock.
use super::advance;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Update {
    Closed,
    Conflict,
    Publish(u64, bool),
}

/// Closure takes priority over a stale snapshot. A failed comparison
/// does not commit the tentative revision or consume the final serial.
#[inline]
#[cfg_attr(verus_only, verus_spec(out => ensures match out {
    Update::Closed => closed || revision == u64::MAX,
    Update::Conflict => !closed && revision < u64::MAX
        && expected.is_some() && expected != Some(revision),
    Update::Publish(next, seal) => !closed && revision < u64::MAX
        && (expected.is_none() || expected == Some(revision))
        && next == revision + 1 && seal == (next == u64::MAX),
}))]
pub(super) fn prepare(revision: u64, closed: bool, expected: Option<u64>) -> Update {
    let (next, seal, ok) = advance(revision, closed);
    if !ok {
        return Update::Closed;
    }
    match expected {
        Some(seen) if seen != revision => Update::Conflict,
        _ => Update::Publish(next, seal),
    }
}
