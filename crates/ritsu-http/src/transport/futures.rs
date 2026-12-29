use ritsu::coop::unconstrained;
use std::{
    future::{poll_fn, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::pin,
    task::Poll,
};

/// Poll a future once and drop it. None means that it cannot proceed, not
/// that the poll budget is spent. Made here, because an async function stores
/// an argument in addition to the place where it is polled.
pub(crate) async fn now<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    let mut future = pin!(unconstrained(make()));
    poll_fn(|cx| {
        Poll::Ready(match future.as_mut().poll(cx) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        })
    })
    .await
}

/// Run a future to completion and destroy it. None reports a panic.
pub(crate) async fn guarded<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    let mut future = Box::pin(make());
    let output = poll_fn(
        |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(poll) => poll.map(Some),
            Err(payload) => {
                discard(payload);
                Poll::Ready(None)
            }
        },
    )
    .await;
    discard(future);
    output
}

/// Drop a value whose destructor may panic, even with a hostile payload.
fn discard<T>(value: T) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        std::mem::forget(payload);
    }
}
