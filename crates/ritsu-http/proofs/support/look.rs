//! What one poll of a stream shows, and what the caller takes from it.
use super::poll::{Outcome, Reason, Sample};
use super::transport_steps::Look;
use std::task::Poll;
use vstd::prelude::*;

verus! {
// The source: a pending poll in coop::look that did not wake the probe has looked
// and found nothing. This is the rule of AsyncRead. A wake during the poll is already committed.
pub(crate) open spec fn sample<E>(p: (Poll<Result<usize,E>>, bool)) -> Sample<()> {
    match p.0 {
        Poll::Ready(Ok(_)) => Sample::Input,
        Poll::Ready(Err(_)) => Sample::Failed,
        Poll::Pending => if p.1 { Sample::Pending(Reason::Interrupted, Some(())) } else { Sample::ConfirmedEmpty },
    }
}
pub(crate) open spec fn report<E>(read: Look<Result<usize,E>>) -> Outcome {
    match read {
        Look::Done(Ok(_)) => Outcome::Input,
        Look::Empty => Outcome::Empty,
        _ => Outcome::Unknown,
    }
}
}
