//! A suspended FIFO operation.
//!
//! The receive side carries a unit token. The send side owns its value until the
//! channel accepts it.
use super::{new_role, RetryRole};
#[cfg(verus_only)]
use vstd::prelude::*;

/// The role and the payload of an unfinished operation.
#[cfg_attr(verus_only, verus_verify)]
pub struct Suspended<P, const SEND: bool> {
    pub role: RetryRole<SEND>,
    pub payload: Option<P>,
}

/// Start an operation that owns `payload`.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.role.ticket.is_none(),
        out.payload == Some(payload),
))]
pub fn suspend<P, const SEND: bool>(payload: P) -> Suspended<P, SEND> {
    Suspended {
        role: new_role::<SEND>(),
        payload: Some(payload),
    }
}

/// Take the payload when the operation completes.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        old(pending).payload.is_some(),
        old(pending).role.ticket.is_none(),
    ensures
        final(pending).payload.is_none(),
        final(pending).role == old(pending).role,
        Some(out) == old(pending).payload,
))]
pub fn consume_pending<P, const SEND: bool>(pending: &mut Suspended<P, SEND>) -> P {
    pending.payload.take().unwrap()
}
