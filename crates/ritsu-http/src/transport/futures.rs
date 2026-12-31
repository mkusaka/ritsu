use ritsu::coop::unconstrained;
use std::{
    future::{poll_fn, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::pin,
    task::Poll,
};

// Tests and the fuzz targets include this file alone.
#[path = "observation.rs"]
mod observation;

/// Poll a future once and drop it. None means that it cannot proceed, not
/// that the poll budget is spent. Made here, because an async function stores
/// an argument in addition to the place where it is polled.
pub(crate) async fn now<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    let mut future = pin!(unconstrained(make()));
    poll_fn(|cx| observation::once(future.as_mut().poll(cx))).await
}

/// Run a future to completion and destroy it. None reports a panic.
pub(crate) async fn guarded<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    guarded_inline(|| Box::pin(make())).await
}

/// Setup already has storage in the connection task. Keep large handlers boxed.
pub(crate) async fn guarded_inline<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    let future = match catch_unwind(AssertUnwindSafe(make)) {
        Ok(future) => future,
        Err(payload) => {
            discard(payload);
            return None;
        }
    };
    let mut slot = pin!(Some(future));
    let mut future = slot.as_mut().as_pin_mut().unwrap();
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
    // Drop in place under the same panic boundary as a boxed handler.
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| slot.set(None))) {
        discard(payload);
    }
    output
}

/// Drop a value whose destructor may panic, even with a hostile payload.
fn discard<T>(value: T) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        std::mem::forget(payload);
    }
}
