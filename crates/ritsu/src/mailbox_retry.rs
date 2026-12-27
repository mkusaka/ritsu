//! A pending send retains its input. Only terminal attempts consume quota.
use super::{TryRecvError, TrySendError};
#[cfg(verus_only)]
use vstd::prelude::*;

/// A full mailbox returns the original value for the next attempt.
#[cfg_attr(verus_only, verus_spec(out => ensures out == match attempt {
    Ok(()) => Ok(Ok(())),
    Err(TrySendError::Full(v)) => Err(v),
    Err(TrySendError::Closed(v)) => Ok(Err(v)),
}))]
pub(super) fn resolve_send<T>(attempt: Result<(), TrySendError<T>>) -> Result<Result<(), T>, T> {
    match attempt {
        Ok(()) => Ok(Ok(())),
        Err(TrySendError::Closed(v)) => Ok(Err(v)),
        Err(TrySendError::Full(v)) => Err(v),
    }
}

/// An empty open mailbox must wait. A closed mailbox returns EOF.
#[cfg_attr(verus_only, verus_spec(out => ensures out == match attempt {
    Ok(v) => Some(Some(v)),
    Err(TryRecvError::Empty) => None,
    Err(TryRecvError::Closed) => Some(None),
}))]
pub(super) fn resolve_receive<T>(attempt: Result<T, TryRecvError>) -> Option<Option<T>> {
    match attempt {
        Ok(v) => Some(Some(v)),
        Err(TryRecvError::Closed) => Some(None),
        Err(TryRecvError::Empty) => None,
    }
}
