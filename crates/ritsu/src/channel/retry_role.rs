//! The side of a channel that a pending operation waits on.
//!
//! Send and receive waiters can both own ticket zero. The side is part of the
//! type, so it stays fixed through polls, registration and destruction.
#[cfg(verus_only)]
use vstd::prelude::*;

/// The ticket of one side, if it is waiting.
#[cfg_attr(verus_only, verus_verify)]
pub struct RetryRole<const SEND: bool> {
    pub ticket: Option<u128>,
}

/// A role without a ticket.
#[cfg_attr(verus_only, verus_spec(out => ensures out.ticket.is_none()))]
pub fn new_role<const SEND: bool>() -> RetryRole<SEND> {
    RetryRole { ticket: None }
}

/// Select the queue that this side waits in.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        if SEND {
            &&& *out == *old(writers)
            &&& *final(out) == *final(writers)
            &&& *final(readers) == *old(readers)
        } else {
            &&& *out == *old(readers)
            &&& *final(out) == *final(readers)
            &&& *final(writers) == *old(writers)
        },
))]
pub fn route<'a, Q, const SEND: bool>(readers: &'a mut Q, writers: &'a mut Q) -> &'a mut Q {
    if SEND {
        writers
    } else {
        readers
    }
}
