//! The state changes of a bounded FIFO.
//!
//! Every channel topology runs them under the lock that owns the queue.
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Why a nonblocking send failed. Both variants return the value, which Debug
/// does not print.
#[cfg_attr(verus_only, verus_verify)]
#[derive(PartialEq, Eq)]
pub enum TrySendError<T> {
    /// There was no room, or it is set aside for a waiting sender. A later call can
    /// succeed.
    Full(T),
    /// The channel is closed. No later call can succeed.
    Closed(T),
}
impl<T> std::fmt::Debug for TrySendError<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Full(_) => "Full(..)",
            Self::Closed(_) => "Closed(..)",
        })
    }
}
/// Why a nonblocking receive returned nothing.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TryRecvError {
    /// Nothing was queued, or it is set aside for a waiting receiver. A value may
    /// still arrive.
    Empty,
    /// The channel is closed and every accepted value has been received.
    Closed,
}

/// Decide whether an operation with `free` units may start. Returns the input
/// if not.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        if closed {
            out == Err::<P, _>(TrySendError::Closed(input))
        } else if free == 0 {
            out == Err::<P, _>(TrySendError::Full(input))
        } else {
            out == Ok::<P, TrySendError<P>>(input)
        },
))]
#[cfg_attr(test, allow(dead_code))]
pub fn admit_input<P>(closed: bool, free: usize, input: P) -> Result<P, TrySendError<P>> {
    if closed {
        Err(TrySendError::Closed(input))
    } else if free == 0 {
        Err(TrySendError::Full(input))
    } else {
        Ok(input)
    }
}

/// Whether a receive can finish, with a value or because the channel is closed.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (closed || free > 0)))]
#[cfg_attr(test, allow(dead_code))]
pub fn permit_read(closed: bool, free: usize) -> bool {
    closed || free > 0
}

/// Append a value, or return it with the reason.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        old(queue)@.len() <= limit,
    ensures
        final(queue)@.len() <= limit,
        closed ==> out == Err::<(), _>(TrySendError::Closed(value)),
        !closed && old(queue)@.len() == limit ==> {
            out == Err::<(), _>(TrySendError::Full(value))
        },
        !closed && old(queue)@.len() < limit ==> out == Ok::<(), TrySendError<T>>(()),
        out.is_ok() ==> final(queue)@ == old(queue)@.push(value),
        out.is_err() ==> final(queue)@ == old(queue)@,
))]
pub fn commit<T>(
    queue: &mut VecDeque<T>,
    closed: bool,
    limit: usize,
    value: T,
) -> Result<(), TrySendError<T>> {
    if closed {
        Err(TrySendError::Closed(value))
    } else if queue.len() >= limit {
        Err(TrySendError::Full(value))
    } else {
        queue.push_back(value);
        Ok(())
    }
}

/// Take the oldest value. A closed queue is drained before it reports Closed.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        old(queue)@.len() > 0 ==> {
            &&& out == Ok::<T, TryRecvError>(old(queue)@[0])
            &&& final(queue)@ == old(queue)@.subrange(1, old(queue)@.len() as int)
        },
        old(queue)@.len() == 0 ==> {
            &&& final(queue)@ == old(queue)@
            &&& out == Err::<T, _>(if closed { TryRecvError::Closed } else { TryRecvError::Empty })
        },
))]
pub fn consume<T>(queue: &mut VecDeque<T>, closed: bool) -> Result<T, TryRecvError> {
    match queue.pop_front() {
        Some(value) => Ok(value),
        None => {
            if closed {
                Err(TryRecvError::Closed)
            } else {
                Err(TryRecvError::Empty)
            }
        }
    }
}

/// Close the queue. Returns whether this call closed it.
#[cfg_attr(verus_only, verus_spec(changed => ensures *final(closed), changed == !*old(closed)))]
pub fn seal(closed: &mut bool) -> bool {
    let changed = !*closed;
    *closed = true;
    changed
}
