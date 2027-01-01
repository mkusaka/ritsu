//! Per-poll work quotas for tasks that reach cooperative checkpoints.
//!
//! Each poll of a task starts with [`DEFAULT_BUDGET`] units. Operations that
//! reach a checkpoint spend one and yield once the budget is gone. These
//! include socket I/O, [`crate::fs`], async channel operations, joins on a `JoinSet` or
//! `TaskGroup`, and the mutex, read-write lock, semaphore and `Notify`. Those
//! yield before taking anything, so yielding never loses a permit or a value.
//!
//! Timers, [`CancellationToken`](crate::sync::CancellationToken), `Event`, latches
//! and barriers are not charged. They can still make progress when polled with
//! an exhausted budget. Nonblocking `try_` calls are not charged either, and
//! computation is never interrupted. Loops using only those need their own
//! [`checkpoint`].
#[cfg(not(ritsu_model))]
use std::cell::Cell;
use std::{
    future::{poll_fn, Future},
    pin::Pin,
    task::{ready, Context, Poll},
};
/// Units of work available to one poll of a task or root future.
pub const DEFAULT_BUDGET: u32 = 64;
#[cfg(not(ritsu_model))]
thread_local! {
    static LEFT: Cell<Option<u32>> = const { Cell::new(None) };
}
#[cfg(ritsu_model)]
use model::LEFT;

/// All threads of a model run on one thread of the system, and each needs a budget of its own.
#[cfg(ritsu_model)]
mod model {
    use std::cell::Cell;
    crate::sys::thread_local! {
        static OWN: Cell<Option<u32>> = Cell::new(None);
    }
    /// The methods of a thread-local cell of the standard library that are used here.
    pub(super) struct Left;
    pub(super) static LEFT: Left = Left;
    impl Left {
        pub(super) fn get(&self) -> Option<u32> {
            OWN.with(Cell::get)
        }
        pub(super) fn set(&self, left: Option<u32>) {
            OWN.with(|own| own.set(left));
        }
        pub(super) fn replace(&self, left: Option<u32>) -> Option<u32> {
            OWN.with(|own| own.replace(left))
        }
    }
}

/// Restore the enclosing poll even after unwinding or a nested executor.
pub(crate) fn scoped<T>(poll: impl FnOnce() -> T) -> T {
    with_budget(Some(DEFAULT_BUDGET), poll)
}

/// Give the next poll its units. For a thread that polls one task after the other and nothing
/// around them, so that nothing has to be restored.
#[cfg_attr(not(feature = "internals"), allow(dead_code))]
#[inline]
pub(crate) fn reset() {
    #[cfg(feature = "diagnostics")]
    crate::diagnostics::count_poll_event(&crate::diagnostics::POLLS);
    LEFT.set(Some(DEFAULT_BUDGET));
}

fn with_budget<T>(budget: Option<u32>, poll: impl FnOnce() -> T) -> T {
    struct Reset(Option<u32>);
    impl Drop for Reset {
        fn drop(&mut self) {
            LEFT.set(self.0);
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::diagnostics::count_poll_event(&crate::diagnostics::POLLS);
    let _guard = Reset(LEFT.replace(budget));
    poll()
}

/// Spend one unit of the current poll's budget. If none is left, wake the task
/// and yield before continuing.
///
/// Add this to loops that may never wait. Outside a Ritsu poll there is no
/// limit and this completes at once.
pub async fn checkpoint() {
    poll_fn(poll_checkpoint).await
}

// Futures with explicit suspended fields can enter the same checkpoint
// without keeping a separate nested future across budget exhaustion.
#[inline]
pub(crate) fn poll_checkpoint(cx: &mut Context<'_>) -> Poll<()> {
    let Some(left) = LEFT.get() else {
        return Poll::Ready(());
    };
    let (next, park) = verus_async::budget::charge(left);
    LEFT.set(Some(next));
    if park {
        defer(cx)
    } else {
        Poll::Ready(())
    }
}

// An unconstrained probe bypasses the ordinary budget, but an interruption
// is not progress. Give control back even when there is no budget to spend.
pub(crate) async fn retry_interrupted() {
    if LEFT.get().is_none() {
        yield_now().await;
    } else {
        checkpoint().await;
    }
}

pub(crate) fn poll_retry_interrupted(cx: &mut Context<'_>) -> Poll<()> {
    if LEFT.get().is_none() {
        defer(cx)
    } else {
        poll_checkpoint(cx)
    }
}

// Operations that can stay pending over many polls charge only when they
// complete. Otherwise polling many idle ones would exhaust the budget before
// reaching the last of them, on every poll.

/// Check under a lock, then dispatch the self-wake after unlocking.
#[inline]
pub(crate) fn exhausted() -> bool {
    LEFT.get() == Some(0)
}

#[inline]
pub(crate) fn defer<T>(cx: &mut Context<'_>) -> Poll<T> {
    #[cfg(feature = "diagnostics")]
    crate::diagnostics::count_poll_event(&crate::diagnostics::BUDGET_YIELDS);
    cx.waker().wake_by_ref();
    Poll::Pending
}

/// Yield if the budget is exhausted. Call before taking anything.
#[inline]
pub(crate) fn poll_available(cx: &mut Context<'_>) -> Poll<()> {
    if exhausted() {
        defer(cx)
    } else {
        Poll::Ready(())
    }
}

/// Charge a completed operation.
#[inline]
pub(crate) fn spend() {
    if let Some(left) = LEFT.get() {
        LEFT.set(Some(verus_async::budget::charge(left).0));
    }
}

thread_local! {
    static LOOK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run a poll whose pending result has to say what a stream holds at this moment.
///
/// A socket may answer an ordinary read from its record of earlier events. In here a read asks
/// the system each time, which can cost one more call. A stream of your own that keeps such a
/// record has to do the same, or wake its task, when [`looks`] says so. The budget still applies, see
/// [`unconstrained`].
pub fn look<T>(poll: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            LOOK.set(self.0);
        }
    }
    let _guard = Reset(LOOK.replace(true));
    poll()
}

/// Whether a poll runs in [`look`].
#[inline]
pub fn looks() -> bool {
    LOOK.get()
}

/// Let other tasks run once, even if budget remains.
pub async fn yield_now() {
    let mut first = true;
    poll_fn(|cx| {
        if std::mem::take(&mut first) {
            #[cfg(feature = "diagnostics")]
            crate::diagnostics::count_poll_event(&crate::diagnostics::EXPLICIT_YIELDS);
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await
}

/// Run a future without a budget, so its checkpoints never yield.
///
/// Use this for a single nonblocking probe, whose pending result must mean
/// that nothing is ready rather than that the budget is spent. The exception is
/// an I/O call that the system interrupted: it can wake the task and be pending
/// once instead of trying again in the same poll. A long loop
/// inside would starve other tasks. The budget of the enclosing task is
/// neither used nor refilled. Dropping this drops the inner future.
pub fn unconstrained<F: Future>(future: F) -> impl Future<Output = F::Output> {
    Unconstrained {
        future: Some(future),
    }
}

pin_project_lite::pin_project! {
    // An async function would store the future twice.
    struct Unconstrained<F> {
        #[pin]
        future: Option<F>,
    }
}

impl<F: Future> Future for Unconstrained<F> {
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let mut slot = self.project().future;
        let future = slot.as_mut().as_pin_mut();
        let future = future.expect("polled after completion");
        let output = ready!(with_budget(None, || future.poll(cx)));
        slot.set(None);
        Poll::Ready(output)
    }
}
