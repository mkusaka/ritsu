//! Wrappers for a single stream operation.
//!
//! They store the inner future once. An async function that takes a future by
//! value stores it twice, which would double the size of a connection's futures
//! at every level.
use pin_project_lite::pin_project;
use ritsu::io::{Elapsed, Timer};
use std::{
    future::Future,
    pin::{pin, Pin},
    task::{Context, Poll},
    time::Instant,
};

pin_project! {
    pub(crate) struct Bounded<F> {
        #[pin]
        future: F,
        timer: Timer,
    }
}

/// Run until `end`, or without a limit. A ready future wins over expiry.
pub(crate) fn bounded<F: Future>(end: Option<Instant>, future: F) -> Bounded<F> {
    let timer = end.map_or_else(Timer::never, Timer::at);
    Bounded { future, timer }
}

impl<F: Future> Future for Bounded<F> {
    type Output = Result<F::Output, Elapsed>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        if let Poll::Ready(value) = this.future.poll(cx) {
            return Poll::Ready(Ok(value));
        }
        Pin::new(this.timer).poll(cx).map(|_| Err(Elapsed))
    }
}

pin_project! {
    pub(crate) struct Attempt<F> {
        #[pin]
        future: F,
    }
}

/// Run one stream operation without a cooperative budget. Its first poll then
/// really tries, even if the task has no budget left, so an expired deadline is
/// not mistaken for a silent peer. The loops around it have checkpoints.
pub(crate) fn attempt<F: Future>(future: F) -> Attempt<F> {
    Attempt { future }
}

impl<F: Future> Future for Attempt<F> {
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        // The wrapper is only needed during the poll.
        pin!(ritsu::coop::unconstrained(self.project().future)).poll(cx)
    }
}
