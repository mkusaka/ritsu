//! Waiting for a time, and limits for operations.
use super::Timer;
use std::{
    future::Future,
    task::Poll,
    time::{Duration, Instant},
};

/// Wait for a duration, measured from the first poll. A duration too large to
/// represent never ends. Dropping the future removes the timer.
///
/// Use [`Interval`](super::Interval) for regular work, since repeated sleeps drift by the time that
/// the work takes.
///
/// # Panics
/// The future panics like [`Timer`] if no timer thread can be started.
///
/// ```
/// use ritsu::{time::sleep, LocalExecutor};
/// use std::time::{Duration, Instant};
///
/// let start = Instant::now();
/// LocalExecutor::new().run_until(sleep(Duration::from_millis(5)));
/// assert!(start.elapsed() >= Duration::from_millis(5));
/// ```
pub async fn sleep(duration: Duration) {
    let timer = Timer::after(duration);
    // A zero sleep never waits, so a loop of them would starve other tasks.
    crate::coop::checkpoint().await;
    timer.await;
}

/// The time limit passed before the operation finished. See [timeout].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

impl std::fmt::Display for Elapsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the deadline elapsed")
    }
}
impl std::error::Error for Elapsed {}

/// Limit the time of an operation. Fails with [`Elapsed`] when the time is up and
/// drops the operation before it returns.
///
/// The time counts from the first poll. The operation is polled first, even with
/// a limit of zero. Completion wins in the poll that observes expiry; a pending
/// operation loses. If the task had no [budget](crate::coop) at poll entry, the
/// operation gets one final poll in the next turn before it can lose.
/// For operations that yield at cooperative checkpoints, this allows at most
/// one budget of work after expiry.
///
/// What a drop means depends on the operation. Bytes that were written stay
/// written, and a blocking job that has started runs on. An operation that never
/// returns from a poll cannot be stopped.
///
/// # Panics
/// The future panics if it is polled after it completed, or like [`Timer`] if no
/// timer thread can be started.
///
/// ```
/// use ritsu::{time::{timeout, Elapsed}, LocalExecutor};
/// use std::time::Duration;
///
/// LocalExecutor::new().run_until(async {
///     let limit = Duration::from_millis(5);
///     assert_eq!(timeout(limit, async { 7 }).await, Ok(7));
///     assert_eq!(timeout(limit, std::future::pending::<()>()).await, Err(Elapsed));
/// });
/// ```
pub fn timeout<F: Future>(
    duration: Duration,
    future: F,
) -> impl Future<Output = Result<F::Output, Elapsed>> {
    Limited {
        limit: Limit::After(duration),
        operation: Some(future),
    }
}

pin_project_lite::pin_project! {
    // An async function that takes a future by value stores it twice, which
    // would double the size of the enclosing futures at every level.
    struct Limited<F> {
        // Dropped before the operation, like the operation itself as soon as
        // there is a result.
        limit: Limit,
        #[pin]
        operation: Option<F>,
    }
}

/// The timer starts with the first poll and uses the clock current then.
enum Limit {
    After(Duration),
    At(Option<Instant>),
    Running(Timer),
    /// The time is up, and the operation has one more poll.
    Over,
}

impl Limit {
    fn timer(&mut self) -> &mut Timer {
        let timer = match self {
            Self::Running(timer) => return timer,
            Self::After(duration) => Timer::after(*duration),
            Self::At(deadline) => deadline.map_or_else(Timer::never, Timer::at),
            Self::Over => Timer::after(Duration::ZERO),
        };
        *self = Self::Running(timer);
        self.timer()
    }
}

impl<F: Future> Future for Limited<F> {
    type Output = Result<F::Output, Elapsed>;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();
        let operation = this.operation.as_mut().as_pin_mut();
        let operation = operation.expect("polled after completion");
        // Without budget an operation yields, whether or not it is ready. `attempt`
        // in ritsu-http and in ritsu-ws repeat more often, see decision 0386.
        let spent = crate::coop::exhausted() && !matches!(this.limit, Limit::Over);
        // Relative waits sample the start, and virtual waits capture their
        // clock, before the operation runs. System absolute waits need neither.
        if matches!(this.limit, Limit::After(_))
            || cfg!(feature = "test-clock")
                && matches!(this.limit, Limit::At(Some(_)) | Limit::Over)
        {
            this.limit.timer();
        }
        let result = std::task::ready!(poll_race(operation, this.limit, cx));
        if spent && result.is_err() {
            *this.limit = Limit::Over;
            return crate::coop::defer(cx);
        }
        *this.limit = Limit::At(None);
        this.operation.set(None);
        Poll::Ready(result)
    }
}

include!("../io/race_steps.rs");
macro_rules! race_item {
    ($item:item) => {
        $item
    };
}
race_steps!(race_item);

fn poll_race<F: Future>(
    operation: std::pin::Pin<&mut F>,
    limit: &mut Limit,
    cx: &mut std::task::Context<'_>,
) -> Poll<Result<F::Output, Elapsed>> {
    let value = match operation.poll(cx) {
        Poll::Ready(v) => Some(v),
        Poll::Pending => None,
    };
    let expired = value.is_none()
        && !matches!(limit, Limit::At(None))
        && std::pin::Pin::new(limit.timer()).poll(cx).is_ready();
    match resolve(value, expired, Elapsed) {
        Some(v) => Poll::Ready(v),
        None => Poll::Pending,
    }
}

/// Like [`timeout`] with a point in time, so that several operations can share one
/// limit. With `None` there is no limit.
pub fn timeout_at<F: Future>(
    deadline: impl Into<Option<Instant>>,
    future: F,
) -> impl Future<Output = Result<F::Output, Elapsed>> {
    Limited {
        limit: Limit::At(deadline.into()),
        operation: Some(future),
    }
}
