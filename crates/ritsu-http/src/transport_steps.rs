//! HTTP/1 transport cursors at suspension points.
use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Only the probe's marked-poll adapter can produce this result.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct ConfirmedEmpty(());

/// What one poll says about the peer. Only `Empty` is evidence that nothing came.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Look<T> {
    Done(T),
    Empty(ConfirmedEmpty),
    /// No fresh observation, or the poll woke its own task before it could tell.
    Unknown,
}

// `fresh` says that an unwoken Pending is backed by this poll's attempt.
// Neither an unmarked poll nor a foreign readiness cache supplies that guarantee.
#[cfg_attr(verus_only, verus_spec(r => ensures
    (r is Empty) == (poll is Pending && fresh && !woken),
    (r is Unknown) == (poll is Pending && (!fresh || woken)),
    match poll { Poll::Ready(v) => r == Look::Done(v), Poll::Pending => true },
))]
pub(super) fn look<T>(poll: Poll<T>, woken: bool, fresh: bool) -> Look<T> {
    match poll {
        Poll::Ready(output) => Look::Done(output),
        Poll::Pending if !fresh || woken => Look::Unknown,
        Poll::Pending => Look::Empty(ConfirmedEmpty(())),
    }
}

#[cfg_attr(verus_only, verus_spec(out => requires start <= input.len(),
    ensures out@ == input@.skip(start as int),
))]
pub(super) fn buffered(input: &[u8], start: usize) -> &[u8] {
    &input[start..]
}

/// Release the send only after resume has returned success.
#[cfg_attr(verus_only, verus_spec(out => requires *old(broken),
    ensures out == result, *final(broken) == result.is_err(),
))]
pub(super) fn end_send<E>(broken: &mut bool, result: Result<(), E>) -> Result<(), E> {
    result?;
    *broken = false;
    Ok(())
}

/// No subsequent send can start until the successful flush path disarms this one.
#[cfg_attr(verus_only, verus_spec(ok => ensures *final(broken), ok == !*old(broken)))]
pub(super) fn begin_send(broken: &mut bool) -> bool {
    let allowed = !*broken;
    *broken = true;
    allowed
}

/// Resumable interim output has no enclosing send to latch a failed flush.
#[cfg_attr(verus_only, verus_spec(ensures *final(broken) == (*old(broken) || !success)))]
pub(super) fn after_flush(broken: &mut bool, success: bool) {
    if !success {
        *broken = true;
    }
}

/// Advance through the first slice, returning only the count in the second.
#[cfg_attr(verus_only, verus_spec(tail =>
    requires *old(sent) + pending <= usize::MAX,
    ensures *old(sent) <= *final(sent) <= *old(sent) + pending,
        *final(sent) + tail == *old(sent) + count,
        tail > 0 ==> *final(sent) == *old(sent) + pending,
        count <= pending ==> tail == 0,
))]
pub(super) fn advance(sent: &mut usize, pending: usize, count: usize) -> usize {
    let first = count.min(pending);
    *sent += first;
    count - first
}

#[cfg_attr(verus_only, verus_spec(requires *old(sent) == old(out).len(),
    ensures *final(sent) == 0, final(out).len() == 0,
))]
pub(super) fn sent_all(sent: &mut usize, out: &mut Vec<u8>) {
    out.clear();
    *sent = 0;
}

#[cfg_attr(verus_only, verus_spec(requires *old(start) + count <= len,
    ensures *final(start) == *old(start) + count, *final(start) <= len,
))]
pub(super) fn consume(start: &mut usize, count: usize, len: usize) {
    *start += count;
    debug_assert!(*start <= len);
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) const BUFFER: usize = 8 * 1024;

#[cfg_attr(verus_only, verus_spec(limit =>
    requires *old(start) == old(input).len(),
    ensures *final(start) == 0, final(input).len() == 0, limit == 8192,
))]
pub(super) fn refill(start: &mut usize, input: &mut Vec<u8>) -> usize {
    debug_assert!(*start == input.len());
    *start = 0;
    input.clear();
    BUFFER
}
