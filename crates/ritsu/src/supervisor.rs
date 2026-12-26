//! Restart failing children and shut them down in order.
//!
//! [supervise] keeps one child running. [Supervisor] runs several and stops
//! all of them when one gives up. Neither spawns anything. A child is any
//! future returned by a start function, so it can run inline or wrap the
//! join handle of a task on some executor.
//!
//! Shutdown is cooperative. Children receive a [CancellationToken] and must
//! return after it is cancelled. The supervisor waits for them without a
//! limit. Give a child its own timeout if it may ignore the token.
use crate::{
    future::{either, Either, FutureSet, Key, Member},
    sync::CancellationToken,
    time::{Backoff, Clock},
};
use std::{
    any::Any,
    collections::VecDeque,
    future::{poll_fn, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    task::Poll,
    time::Duration,
};

/// When to start a child again after it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// Run once.
    Never,
    /// Restart after an error or a panic.
    OnFailure,
    /// Restart after every return.
    Always,
}

/// The number of restarts tolerated within a sliding window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestartLimit {
    /// Restarts allowed in the window. Zero forbids any restart.
    pub max: u32,
    /// The length of the window.
    pub window: Duration,
}

/// The restart policy of one child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChildSpec {
    /// When to restart.
    pub restart: Restart,
    /// When to give up. None restarts forever.
    pub limit: Option<RestartLimit>,
    /// The delay before each restart, by number of consecutive restarts.
    pub backoff: Backoff,
    /// A run at least this long resets the backoff.
    pub healthy_after: Duration,
}
impl ChildSpec {
    /// Allow 5 restarts per minute, with delays from 100 ms up to 10 s and a
    /// reset after a run of one minute.
    pub const fn new(restart: Restart) -> Self {
        Self {
            restart,
            limit: Some(RestartLimit {
                max: 5,
                window: Duration::from_secs(60),
            }),
            backoff: Backoff::exponential(Duration::from_millis(100), Duration::from_secs(10)),
            healthy_after: Duration::from_secs(60),
        }
    }
}

/// How a run failed.
#[derive(Debug)]
pub enum Failure<E> {
    /// The child returned an error.
    Error(E),
    /// The start function, the child or its destructor panicked.
    Panic(Box<dyn Any + Send>),
}

/// Why supervision of a child ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The child succeeded and its policy asks for no restart.
    Completed,
    /// The child failed and its policy asks for no restart.
    Failed,
    /// The child needed more restarts than its limit allows.
    Exhausted,
    /// The token was cancelled.
    Shutdown,
}

/// The final state of a supervised child.
#[derive(Debug)]
pub struct Report<E> {
    /// Why supervision ended.
    pub reason: Reason,
    /// How often the child was started again.
    pub restarts: u64,
    /// The result of the last run. None if the child never started.
    pub last: Option<Result<(), Failure<E>>>,
}

/// Run a child inside an unwind boundary. A panic in its destructor counts
/// as a failure of the run.
async fn contained<E, F>(start: impl FnOnce() -> F) -> Result<(), Failure<E>>
where
    F: Future<Output = Result<(), E>>,
{
    let child = catch_unwind(AssertUnwindSafe(|| Box::pin(start()))).map_err(Failure::Panic)?;
    let mut child = Member(Some(child));
    let result = poll_fn(|cx| {
        match catch_unwind(AssertUnwindSafe(|| {
            child.0.as_mut().unwrap().as_mut().poll(cx)
        })) {
            Ok(polled) => polled.map_err(Failure::Error),
            Err(payload) => Poll::Ready(Err(Failure::Panic(payload))),
        }
    })
    .await;
    match catch_unwind(AssertUnwindSafe(|| drop(child.release()))) {
        Ok(()) => result,
        Err(payload) => {
            // The destructor failure wins. Retire the displaced result separately.
            drop(Member(Some(result)));
            Err(Failure::Panic(payload))
        }
    }
}

/// Keep one child running according to its policy.
///
/// `start` receives a clone of `shutdown` for each run. After cancellation
/// this waits for the current run and starts no other one. A pending restart
/// delay ends immediately. If the token is cancelled at the start, the child
/// never runs.
///
/// Dropping the returned future drops the current run without waiting. If
/// the child wraps a join handle, the effect on the task is up to that
/// handle. Cancel the token and await the report for an orderly end.
pub async fn supervise<C, S, F, E>(
    spec: ChildSpec,
    clock: C,
    shutdown: CancellationToken,
    mut start: S,
) -> Report<E>
where
    C: Clock,
    S: FnMut(CancellationToken) -> F,
    F: Future<Output = Result<(), E>>,
{
    let mut report = Report {
        reason: Reason::Shutdown,
        restarts: 0,
        last: None,
    };
    let mut last = Member(None);
    let mut recent = VecDeque::new();
    let mut streak = 0u32;
    while !shutdown.is_cancelled() {
        let started = clock.now();
        let result = contained(|| start(shutdown.clone())).await;
        let failed = result.is_err();
        drop(Member(last.0.replace(result)));
        if shutdown.is_cancelled() {
            break;
        }
        match spec.restart {
            Restart::Always => {}
            Restart::OnFailure if failed => {}
            _ => {
                report.reason = if failed {
                    Reason::Failed
                } else {
                    Reason::Completed
                };
                break;
            }
        }
        let now = clock.now();
        if let Some(RestartLimit { max, window }) = spec.limit {
            while recent.front().is_some_and(|at| now - *at >= window) {
                recent.pop_front();
            }
            if recent.len() >= max as usize {
                report.reason = Reason::Exhausted;
                break;
            }
            recent.push_back(now);
        }
        if now - started >= spec.healthy_after {
            streak = 0;
        }
        let delay = spec.backoff.delay(streak);
        streak = streak.saturating_add(1);
        if !delay.is_zero() {
            let wait = clock.sleep_until(now.saturating_add(delay));
            if let Either::Left(()) = either(shutdown.cancelled(), wait).await {
                break;
            }
        }
        // A child that fails at once without a delay must not spin.
        crate::coop::checkpoint().await;
        if !shutdown.is_cancelled() {
            report.restarts += 1;
        }
    }
    report.last = last.0.take();
    report
}

/// A boxed child for a [Supervisor] with different kinds of children.
pub type BoxChild<'a, E> = Pin<Box<dyn Future<Output = Report<E>> + Send + 'a>>;

/// Runs children together and stops them together.
///
/// Children are usually [supervise] futures that use [token](Self::token).
/// A child that ends as [Reason::Failed] or [Reason::Exhausted] cancels its
/// siblings. A completed child does not affect them.
///
/// Dropping the supervisor, or its [run](Self::run) future, cancels the
/// children's token and drops the children in insertion order without
/// waiting for them.
pub struct Supervisor<F> {
    shutdown: CancellationToken,
    token: CancellationToken,
    children: FutureSet<F>,
}

impl<F> Supervisor<F> {
    /// Create a supervisor that stops when `shutdown` is cancelled. The
    /// supervisor itself never cancels that token.
    pub fn new(shutdown: CancellationToken) -> Self {
        Self {
            shutdown,
            token: CancellationToken::new(),
            children: FutureSet::new(),
        }
    }
    /// The token that stops the children of this supervisor.
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}

impl<E, F: Future<Output = Report<E>>> Supervisor<F> {
    /// Add a child. It is first polled by [run](Self::run).
    pub fn add(&mut self, child: F) -> Key {
        self.children.push(child)
    }

    /// Run until every child has ended and return reports in that order.
    ///
    /// A panic in a child future outside [supervise] reaches the caller and
    /// drops the other children.
    pub async fn run(mut self) -> Vec<(Key, Report<E>)> {
        let mut reports = crate::runtime::Collected(Vec::with_capacity(self.children.len()));
        loop {
            let ended = if self.token.is_cancelled() {
                self.children.next_with_key().await
            } else {
                match either(self.shutdown.cancelled(), self.children.next_with_key()).await {
                    Either::Left(()) => {
                        self.token.cancel();
                        continue;
                    }
                    Either::Right(ended) => ended,
                }
            };
            let Some((key, report)) = ended else {
                return reports.into_vec();
            };
            let failed = matches!(report.reason, Reason::Failed | Reason::Exhausted);
            reports.0.push((key, report));
            if failed {
                self.token.cancel();
            }
        }
    }
}

impl<F> Drop for Supervisor<F> {
    fn drop(&mut self) {
        self.token.cancel();
    }
}
