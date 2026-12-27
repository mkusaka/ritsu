//! Last producer seals the FIFO. Last consumer also discards queued values.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum CloseKind {
    Explicit,
    ProducersGone,
    ConsumersGone,
}

/// Determine which resources are released and whether callbacks run guarded.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.0 == (kind == CloseKind::ConsumersGone),
        out.1 == (kind != CloseKind::Explicit),
        out.0 ==> out.1,
))]
pub(super) fn policy(kind: CloseKind) -> (bool, bool) {
    match kind {
        CloseKind::Explicit => (false, false),
        CloseKind::ProducersGone => (false, true),
        CloseKind::ConsumersGone => (true, true),
    }
}

/// Direct endpoints and the last shared handle use the same role mapping.
#[cfg_attr(verus_only, verus_spec(kind => ensures
    kind == if sending { CloseKind::ProducersGone } else { CloseKind::ConsumersGone },
))]
pub(super) fn final_endpoint(sending: bool) -> CloseKind {
    if sending {
        CloseKind::ProducersGone
    } else {
        CloseKind::ConsumersGone
    }
}
