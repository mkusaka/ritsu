//! Per-poll work quotas that keep a busy task from starving its peers.
//!
//! Each poll of a task starts with [`DEFAULT_BUDGET`] units. Operations that
//! reach a checkpoint spend one and yield once the budget is gone. These
//! include socket I/O, [`crate::fs`], the queues in [`crate::channel`] and
//! joins on a `JoinSet` or `TaskGroup`. The locks, semaphore, notifications,
//! [`crate::oneshot`] and [`crate::mailbox`] do not. A loop that only uses
//! those needs its own [`checkpoint`]. Computation is never interrupted.
use std::{
    cell::Cell,
    future::{poll_fn, Future},
    pin::pin,
    task::{Context, Poll},
};
/// Units of work available to one poll of a task or root future.
pub const DEFAULT_BUDGET: u32 = 64;
thread_local! {
    static LEFT: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Restore the enclosing poll even after unwinding or a nested executor.
pub(crate) fn scoped<T>(poll: impl FnOnce() -> T) -> T {
    with_budget(Some(DEFAULT_BUDGET), poll)
}

fn with_budget<T>(budget: Option<u32>, poll: impl FnOnce() -> T) -> T {
    struct Reset(Option<u32>);
    impl Drop for Reset {
        fn drop(&mut self) {
            LEFT.set(self.0);
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::diagnostics::POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
        #[cfg(feature = "diagnostics")]
        crate::diagnostics::BUDGET_YIELDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        cx.waker().wake_by_ref();
        Poll::Pending
    } else {
        Poll::Ready(())
    }
}

/// Let other tasks run once, even if budget remains.
pub async fn yield_now() {
    let mut first = true;
    poll_fn(|cx| {
        if std::mem::take(&mut first) {
            #[cfg(feature = "diagnostics")]
            crate::diagnostics::EXPLICIT_YIELDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
/// that nothing is ready rather than that the budget is spent. A long loop
/// inside would starve other tasks. The budget of the enclosing task is
/// neither used nor refilled. Dropping this drops the inner future.
pub async fn unconstrained<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    poll_fn(|cx| with_budget(None, || future.as_mut().poll(cx))).await
}
