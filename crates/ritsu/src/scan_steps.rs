#[cfg(verus_only)]
use vstd::prelude::*;

// A status-only update is not a scan. Once queued, a backup stays recorded.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.0 == if scan.is_some() && n < u64::MAX { n + 1 } else { n as int },
        out.1 == (seen || scan == Some(true)),
    no_unwind
))]
pub(crate) fn next_scan(n: u64, seen: bool, scan: Option<bool>) -> (u64, bool) {
    match scan {
        None => (n, seen),
        Some(queued) => (n.saturating_add(1), seen || queued),
    }
}
