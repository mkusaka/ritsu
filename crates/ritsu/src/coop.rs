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

#[derive(Clone, Copy)]
enum Budget {
    Unconstrained,
    Task(u32),
    Probe(Probe),
}

#[derive(Clone, Copy)]
enum Probe {
    Retry,
    Used,
    Exhausted,
}

#[cfg(not(ritsu_model))]
thread_local! {
    static LEFT: Cell<Budget> = const { Cell::new(Budget::Unconstrained) };
}
#[cfg(ritsu_model)]
use model::LEFT;

/// All threads of a model run on one thread of the system, and each needs a budget of its own.
#[cfg(ritsu_model)]
mod model {
    use super::Budget;
    use std::cell::Cell;
    crate::sys::thread_local! {
        static OWN: Cell<Budget> = Cell::new(Budget::Unconstrained);
    }
    /// The methods of a thread-local cell of the standard library that are used here.
    pub(super) struct Left;
    pub(super) static LEFT: Left = Left;
    impl Left {
        pub(super) fn get(&self) -> Budget {
            OWN.with(Cell::get)
        }
        pub(super) fn set(&self, left: Budget) {
            OWN.with(|own| own.set(left));
        }
        pub(super) fn replace(&self, left: Budget) -> Budget {
            OWN.with(|own| own.replace(left))
        }
    }
}

/// Restore the enclosing poll even after unwinding or a nested executor.
pub(crate) fn scoped<T>(poll: impl FnOnce() -> T) -> T {
    with_budget(Budget::Task(DEFAULT_BUDGET), poll)
}

/// Give the next poll its units. For a thread that polls one task after the other and nothing
/// around them, so that nothing has to be restored.
#[cfg_attr(not(feature = "internals"), allow(dead_code))]
#[inline]
pub(crate) fn reset() {
    #[cfg(feature = "diagnostics")]
    crate::diagnostics::count_poll_event(&crate::diagnostics::POLLS);
    LEFT.set(Budget::Task(DEFAULT_BUDGET));
}

fn with_budget<T>(budget: Budget, poll: impl FnOnce() -> T) -> T {
    struct Reset(Budget);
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
    let left = match LEFT.get() {
        Budget::Task(left) => left,
        // A layered transport may try its input again within the same poll.
        Budget::Probe(Probe::Exhausted) => return defer(cx),
        _ => return Poll::Ready(()),
    };
    let (next, park) = verus_async::budget::charge(left);
    LEFT.set(Budget::Task(next));
    if park {
        defer(cx)
    } else {
        Poll::Ready(())
    }
}

// Only interruptions spend a probe's allowance, including those caught inside
// another transport layer. An ordinary checkpoint never spends it.
fn retry_probe(probe: Probe) -> bool {
    let retry = matches!(probe, Probe::Retry);
    LEFT.set(Budget::Probe(if retry {
        Probe::Used
    } else {
        Probe::Exhausted
    }));
    retry
}

pub(crate) async fn retry_interrupted() {
    match LEFT.get() {
        Budget::Task(_) => checkpoint().await,
        Budget::Probe(_) => poll_fn(poll_retry_interrupted).await,
        Budget::Unconstrained => yield_now().await,
    }
}

pub(crate) fn poll_retry_interrupted(cx: &mut Context<'_>) -> Poll<()> {
    match LEFT.get() {
        Budget::Task(_) => poll_checkpoint(cx),
        Budget::Probe(probe) if retry_probe(probe) => Poll::Ready(()),
        _ => defer(cx),
    }
}

/// Poll I/O once without charging ordinary checkpoints, allowing one retry
/// after `Interrupted` in Ritsu's checked reads and readiness helpers. `None`
/// means pending without exhausting that retry. Repeated interruptions report
/// `Interrupted`, not `None`. The caller must drop the operation after the poll.
pub fn probe_io<T>(poll: impl FnOnce() -> Poll<std::io::Result<T>>) -> Option<std::io::Result<T>> {
    with_budget(Budget::Probe(Probe::Retry), || match poll() {
        Poll::Ready(result) => Some(result),
        Poll::Pending if matches!(LEFT.get(), Budget::Probe(Probe::Exhausted)) => {
            Some(Err(std::io::ErrorKind::Interrupted.into()))
        }
        Poll::Pending => None,
    })
}

// Operations that can stay pending over many polls charge only when they
// complete. Otherwise polling many idle ones would exhaust the budget before
// reaching the last of them, on every poll.

/// Check under a lock, then dispatch the self-wake after unlocking.
#[inline]
pub(crate) fn exhausted() -> bool {
    matches!(LEFT.get(), Budget::Task(0))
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
    if let Budget::Task(left) = LEFT.get() {
        LEFT.set(Budget::Task(verus_async::budget::charge(left).0));
    }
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
/// neither used nor refilled. Inside [`probe_io`], the probe's retry limit
/// still applies. Dropping this drops the inner future.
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
        let output = ready!(if matches!(LEFT.get(), Budget::Probe(_)) {
            future.poll(cx)
        } else {
            with_budget(Budget::Unconstrained, || future.poll(cx))
        });
        slot.set(None);
        Poll::Ready(output)
    }
}
