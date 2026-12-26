//! Per-poll work quotas. Only operations reaching a checkpoint cooperate.
use std::{
    cell::Cell,
    future::poll_fn,
    task::{Context, Poll},
};
pub const DEFAULT_BUDGET: u32 = 64;
thread_local! {
    static LEFT: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Restore the enclosing poll even after unwinding or a nested executor.
pub(crate) fn scoped<T>(poll: impl FnOnce() -> T) -> T {
    struct Reset(Option<u32>);
    impl Drop for Reset {
        fn drop(&mut self) {
            LEFT.set(self.0);
        }
    }
    let _guard = Reset(LEFT.replace(Some(DEFAULT_BUDGET)));
    poll()
}

/// Spend a unit of work, or yield before making any external change.
/// Outside a Ritsu poll there is no ambient limit.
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
        cx.waker().wake_by_ref();
        Poll::Pending
    } else {
        Poll::Ready(())
    }
}

/// Relinquish one turn even if budget remains.
pub async fn yield_now() {
    let mut first = true;
    poll_fn(|cx| {
        if std::mem::take(&mut first) {
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await
}
