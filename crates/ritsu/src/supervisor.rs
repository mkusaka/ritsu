//! Restart failing children and shut them down in order.
//!
//! [supervise] keeps one child running. A [Supervisor] runs several, restarts
//! them together if its [Strategy] asks for it, and accepts more while it
//! runs. Neither spawns anything. A child is any future returned by a start
//! function, so it can run inline or wrap the join handle of a task on some
//! executor.
//!
//! Shutdown is cooperative. Children receive a [CancellationToken] and must
//! return after it is cancelled. Those that take longer than
//! [ChildSpec::grace] are aborted, by default after one minute. A shutdown
//! takes at most that time and [ChildSpec::cleanup], unless a child blocks the
//! thread of the supervisor itself.
use crate::{
    blocking::caught,
    channel::mpsc,
    future::{either, Either, FutureSet, Member},
    runtime::{JoinError, RemoteTask, Spawner},
    sync::CancellationToken,
    time::{Backoff, Clock, Monotonic},
};
use std::{
    any::Any,
    collections::{BTreeMap, VecDeque},
    future::{poll_fn, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    task::Poll,
    time::Duration,
};

pub(crate) mod spawned;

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
#[non_exhaustive]
pub struct ChildSpec {
    /// When to restart.
    pub restart: Restart,
    /// When to give up. None restarts forever. In a [Supervisor] a child
    /// that gives up stops all its siblings too.
    pub limit: Option<RestartLimit>,
    /// The delay before each restart, by number of consecutive restarts.
    pub backoff: Backoff,
    /// A run at least this long resets the backoff.
    pub healthy_after: Duration,
    /// How long a run may continue after its token was cancelled. Then it is
    /// aborted with its hook, or dropped if it has none. None waits forever.
    pub grace: Option<Duration>,
    /// How long a shutdown waits for an aborted run to end. Then it leaves the
    /// run behind and reports [Failure::Aborted]. None waits forever.
    ///
    /// An abort normally takes effect at the next await of the child. Only one
    /// that blocks its thread, in a poll or a destructor, should reach this
    /// limit, so leave room for a busy machine. A group restart has no such
    /// limit, so that no two runs overlap.
    pub cleanup: Option<Duration>,
}
impl ChildSpec {
    /// Restart without a limit, with delays from 100 ms up to 10 s and a reset
    /// after a run of one minute. The grace period is one minute, and aborted
    /// runs have 5 seconds to end.
    ///
    /// The minute leaves room for a child that has a limit of its own, such as
    /// an HTTP server, which takes up to 35 seconds. If something else stops
    /// your program earlier, set a shorter [grace](Self::grace). None there
    /// lets one child hold up the shutdown and each group restart for ever.
    ///
    /// A child that always fails is thus tried about every 10 seconds, and
    /// its siblings do not notice. Watch it with [Supervisor::on_restart], or
    /// choose [give_up_after](Self::give_up_after) if the program should
    /// rather end than run without this child.
    pub const fn new(restart: Restart) -> Self {
        Self {
            restart,
            limit: None,
            backoff: Backoff::exponential(Duration::from_millis(100), Duration::from_secs(10)),
            healthy_after: Duration::from_secs(60),
            grace: Some(Duration::from_secs(60)),
            cleanup: Some(Duration::from_secs(5)),
        }
    }

    /// Give up after more than `max` restarts within `window`.
    ///
    /// In a [Supervisor] this escalates: all children stop and
    /// [Supervisor::run] returns, so that the caller can restart everything
    /// or exit. The delays count towards the window. With the default backoff
    /// a child that fails at once needs about 7 restarts in the first 10
    /// seconds and 12 in the first minute. A higher limit is never reached.
    ///
    /// ```
    /// use ritsu::supervisor::{ChildSpec, Restart};
    /// use std::time::Duration;
    ///
    /// let spec = ChildSpec::new(Restart::OnFailure);
    /// assert_eq!(spec.limit, None);
    /// let spec = spec.give_up_after(5, Duration::from_secs(60));
    /// assert_eq!(spec.limit.unwrap().max, 5);
    /// ```
    pub const fn give_up_after(mut self, max: u32, window: Duration) -> Self {
        self.limit = Some(RestartLimit { max, window });
        self
    }
}

/// How a run failed.
#[derive(Debug)]
pub enum Failure<E> {
    /// The child returned an error.
    Error(E),
    /// The start function, the child, its destructor or its abort hook
    /// panicked.
    Panic(Box<dyn Any + Send>),
    /// The run exceeded its grace period and was dropped. A task that blocks
    /// its worker can still be running, see [ChildSpec::cleanup].
    Aborted,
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
    /// The child was stopped together with a failing sibling, and its policy
    /// is [Restart::Never].
    Stopped,
}

/// The final state of a supervised child.
#[derive(Debug)]
#[non_exhaustive]
pub struct Report<E> {
    /// Why supervision ended.
    pub reason: Reason,
    /// How often the child was started again.
    pub restarts: u64,
    /// The result of the last run. None if the child never started.
    pub last: Option<Result<(), Failure<E>>>,
    /// The last run exceeded its grace period.
    pub aborted: bool,
}

/// The part of a report that is known while a child is supervised. An
/// abandoned result must not interrupt the cleanup of other children.
struct Progress<E> {
    restarts: u64,
    last: Member<Result<(), Failure<E>>>,
    aborted: bool,
}
impl<E> Progress<E> {
    fn new() -> Self {
        Self {
            restarts: 0,
            last: Member(None),
            aborted: false,
        }
    }
    fn record(&mut self, end: RunEnd<E>) {
        self.aborted = end.aborted;
        drop(Member(self.last.0.replace(end.result)));
    }
    /// Count the next run unless it is the first.
    fn restart(&mut self) {
        self.restarts += u64::from(self.last.0.is_some());
    }
    fn finish(mut self, reason: Reason) -> Report<E> {
        Report {
            reason,
            restarts: self.restarts,
            last: self.last.0.take(),
            aborted: self.aborted,
        }
    }
}

type Payload = Box<dyn Any + Send>;

/// Run a child inside an unwind boundary. A panic in its destructor counts
/// as a failure of the run.
async fn contained<E, F>(child: Pin<Box<F>>) -> Result<(), Failure<E>>
where
    F: Future<Output = Result<(), E>> + ?Sized,
{
    let mut child = Member(Some(child));
    let result = poll_fn(
        |cx| match caught(|| child.0.as_mut().unwrap().as_mut().poll(cx)) {
            Ok(polled) => polled.map_err(Failure::Error),
            Err(payload) => Poll::Ready(Err(Failure::Panic(payload))),
        },
    )
    .await;
    match caught(|| drop(child.release())) {
        Ok(()) => result,
        Err(payload) => {
            // The destructor failure wins. Retire the displaced result separately.
            drop(Member(Some(result)));
            Err(Failure::Panic(payload))
        }
    }
}

struct RunEnd<E> {
    result: Result<(), Failure<E>>,
    aborted: bool,
}

/// Wait for a started child. After cancellation, enforce the grace period.
/// `closing` tells that no other run will follow, so an aborted one that does
/// not end can be left behind.
async fn run_once<C, E, F, A>(
    clock: &C,
    stop: &CancellationToken,
    closing: &CancellationToken,
    spec: ChildSpec,
    started: Result<(Pin<Box<F>>, Option<A>), Payload>,
) -> RunEnd<E>
where
    C: Clock,
    F: Future<Output = Result<(), E>> + ?Sized,
    A: FnOnce(),
{
    let finished = |result| RunEnd {
        result,
        aborted: false,
    };
    let (child, abort) = match started {
        Ok(started) => started,
        Err(payload) => return finished(Err(Failure::Panic(payload))),
    };
    let mut abort = Member(abort);
    let mut run = Box::pin(contained(child));
    let Some(grace) = spec.grace else {
        return finished(run.await);
    };
    let expired = |token: CancellationToken, limit: Duration| async move {
        token.cancelled().await;
        let deadline = clock.now().saturating_add(limit);
        clock.sleep_until(deadline).await;
    };
    if let Either::Left(result) = either(run.as_mut(), expired(stop.clone(), grace)).await {
        return finished(result);
    }
    let hook = abort.0.take();
    let hook = hook.map(caught);
    let result = match hook {
        Some(Ok(())) => {
            let Some(cleanup) = spec.cleanup else {
                return RunEnd {
                    result: run.await,
                    aborted: true,
                };
            };
            match either(run.as_mut(), expired(closing.clone(), cleanup)).await {
                Either::Left(result) => result,
                Either::Right(()) => {
                    drop(run);
                    Err(Failure::Aborted)
                }
            }
        }
        // Without a working hook, dropping the run is all that is left.
        failed => {
            // The run contains panics of the child it drops.
            drop(run);
            match failed {
                Some(Err(payload)) => Err(Failure::Panic(payload)),
                _ => Err(Failure::Aborted),
            }
        }
    };
    RunEnd {
        result,
        aborted: true,
    }
}

/// Past restarts of one child.
#[derive(Default)]
struct History {
    recent: VecDeque<Duration>,
    streak: u32,
}
impl History {
    /// Decide what follows a run. Return the time of the restart, or the
    /// reason to stop.
    fn next(
        &mut self,
        spec: &ChildSpec,
        failed: bool,
        started: Duration,
        now: Duration,
    ) -> Result<Duration, Reason> {
        match spec.restart {
            Restart::Always => {}
            Restart::OnFailure if failed => {}
            _ if failed => return Err(Reason::Failed),
            _ => return Err(Reason::Completed),
        }
        if let Some(RestartLimit { max, window }) = spec.limit {
            let old = |at: &Duration| now.saturating_sub(*at) >= window;
            while self.recent.front().is_some_and(old) {
                self.recent.pop_front();
            }
            if self.recent.len() >= max as usize {
                return Err(Reason::Exhausted);
            }
            self.recent.push_back(now);
        }
        if now.saturating_sub(started) >= spec.healthy_after {
            self.streak = 0;
        }
        let delay = spec.backoff.delay(self.streak);
        self.streak = self.streak.saturating_add(1);
        Ok(now.saturating_add(delay))
    }
}

/// Keep one child running according to its policy.
///
/// `start` receives a clone of `shutdown` for each run. After cancellation
/// this waits for the current run and starts no other one. If the run exceeds
/// [ChildSpec::grace], it is dropped. Use [supervise_abortable] if dropping
/// the future does not stop the work. A pending restart delay ends
/// immediately. If the token is cancelled at the start, the child never runs.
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
    keep_running(spec, clock, shutdown, move |stop| {
        (start(stop), None::<fn()>)
    })
    .await
}

/// Like [supervise], for children that need help to stop.
///
/// `start` returns the child and an abort hook for that run. The hook is
/// called once if the run exceeds [ChildSpec::grace], for example to abort a
/// spawned task. Afterwards this waits for the run for at most
/// [ChildSpec::cleanup], so the hook must make the future complete. Then the run
/// is dropped, which also happens at once if the hook panics.
pub async fn supervise_abortable<C, S, F, A, E>(
    spec: ChildSpec,
    clock: C,
    shutdown: CancellationToken,
    mut start: S,
) -> Report<E>
where
    C: Clock,
    S: FnMut(CancellationToken) -> (F, A),
    F: Future<Output = Result<(), E>>,
    A: FnOnce(),
{
    keep_running(spec, clock, shutdown, move |stop| {
        let (child, abort) = start(stop);
        (child, Some(abort))
    })
    .await
}

async fn keep_running<C, S, F, A, E>(
    spec: ChildSpec,
    clock: C,
    shutdown: CancellationToken,
    mut start: S,
) -> Report<E>
where
    C: Clock,
    S: FnMut(CancellationToken) -> (F, Option<A>),
    F: Future<Output = Result<(), E>>,
    A: FnOnce(),
{
    let mut progress = Progress::new();
    let mut reason = Reason::Shutdown;
    let mut history = History::default();
    while !shutdown.is_cancelled() {
        progress.restart();
        let began = clock.now();
        let started = caught(|| {
            let (child, abort) = start(shutdown.clone());
            (Box::pin(child), abort)
        });
        let end = run_once(&clock, &shutdown, &shutdown, spec, started).await;
        let failed = end.result.is_err();
        progress.record(end);
        if shutdown.is_cancelled() {
            break;
        }
        let now = clock.now();
        match history.next(&spec, failed, began, now) {
            Err(end) => {
                reason = end;
                break;
            }
            Ok(at) if at > now => {
                let _ = either(shutdown.cancelled(), clock.sleep_until(at)).await;
            }
            Ok(_) => {}
        }
        // A child that fails at once without a delay must not spin.
        crate::coop::checkpoint().await;
    }
    progress.finish(reason)
}

/// Which children restart when one of them does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Strategy {
    /// Only the child itself.
    #[default]
    OneForOne,
    /// All children.
    OneForAll,
    /// The child and those added after it.
    RestForOne,
}

/// Identifies a child of a [Supervisor]. Ids increase in the order of the
/// `add` calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChildId(u64);

/// The supervisor has ended or is shutting down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SupervisorClosed;
impl std::fmt::Display for SupervisorClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("supervisor closed")
    }
}
impl std::error::Error for SupervisorClosed {}

/// A failed or finished run that will be repeated. See
/// [Supervisor::on_restart].
#[derive(Debug)]
#[non_exhaustive]
pub struct Restarting<'a, E> {
    /// How the run ended.
    pub last: &'a Result<(), Failure<E>>,
    /// How often the child was started again before this.
    pub restarts: u64,
    /// The time until its next start. A group restart can take longer.
    pub delay: Duration,
}

type OnRestart<E> = Box<dyn FnMut(ChildId, Restarting<'_, E>) + Send>;
type BoxRun<E> = Pin<Box<dyn Future<Output = Result<(), E>> + Send>>;
type BoxAbort = Box<dyn FnOnce() + Send>;
type BoxStart<E> = Box<dyn FnMut(CancellationToken) -> (BoxRun<E>, Option<BoxAbort>) + Send>;

struct NewChild<E> {
    id: ChildId,
    spec: ChildSpec,
    start: Member<BoxStart<E>>,
}

/// Adds children to a [Supervisor], also while it runs.
///
/// The supervisor keeps running while a handle exists. Drop all handles, or
/// cancel its shutdown token, to let it end.
pub struct SupervisorHandle<E> {
    children: mpsc::Sender<NewChild<E>>,
    next: Arc<AtomicU64>,
}
impl<E> Clone for SupervisorHandle<E> {
    fn clone(&self) -> Self {
        Self {
            children: self.children.clone(),
            next: self.next.clone(),
        }
    }
}
impl<E: Send + 'static> SupervisorHandle<E> {
    /// Add a child. A running supervisor starts it soon. If a group restart
    /// is in progress, the child starts together with that group.
    ///
    /// A run that exceeds [ChildSpec::grace] is dropped. The number of children
    /// has no limit, so count them if a client can cause one.
    pub fn add<S, F>(&self, spec: ChildSpec, mut start: S) -> Result<ChildId, SupervisorClosed>
    where
        S: FnMut(CancellationToken) -> F + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
    {
        self.submit(
            spec,
            Box::new(move |stop| (Box::pin(start(stop)) as BoxRun<E>, None)),
        )
    }

    /// Add a child with an abort hook for each run. See
    /// [supervise_abortable] for the contract of the hook.
    pub fn add_abortable<S, F, A>(
        &self,
        spec: ChildSpec,
        mut start: S,
    ) -> Result<ChildId, SupervisorClosed>
    where
        S: FnMut(CancellationToken) -> (F, A) + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
        A: FnOnce() + Send + 'static,
    {
        self.submit(
            spec,
            Box::new(move |stop| {
                let (child, abort) = start(stop);
                (Box::pin(child) as BoxRun<E>, Some(Box::new(abort) as _))
            }),
        )
    }

    /// Add a child whose runs are tasks of a runtime.
    ///
    /// Each run waits for capacity like
    /// [spawn_wait](crate::runtime::Spawner::spawn_wait). A panic is reported
    /// as [Failure::Panic]. If the runtime shuts down, the run fails with an
    /// error converted from [JoinError]. A run that exceeds
    /// [ChildSpec::grace] is aborted, and the supervisor waits until its task
    /// was destroyed, so a new run never overlaps with an old one. A task that
    /// blocks its worker therefore also blocks a group restart. A shutdown
    /// leaves it behind after [ChildSpec::cleanup], and
    /// [Runtime::shutdown_timeout](crate::Runtime::shutdown_timeout) then names
    /// the worker.
    ///
    /// Dropping the supervisor cancels the task without waiting. `start` is
    /// called by the supervisor, not on a worker.
    pub fn add_spawned<S, F>(
        &self,
        spec: ChildSpec,
        spawner: &Spawner,
        mut start: S,
    ) -> Result<ChildId, SupervisorClosed>
    where
        S: FnMut(CancellationToken) -> F + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
        E: From<JoinError>,
    {
        let spawner = spawner.clone();
        self.add_abortable(spec, move |stop| {
            let aborted = CancellationToken::new();
            let abort = aborted.clone();
            let run = run_spawned(spawner.clone(), start(stop), aborted);
            (run, move || {
                abort.cancel();
            })
        })
    }

    fn submit(&self, spec: ChildSpec, start: BoxStart<E>) -> Result<ChildId, SupervisorClosed> {
        let id = ChildId(self.next.fetch_add(1, Ordering::Relaxed));
        let start = Member(Some(start));
        let child = NewChild { id, spec, start };
        match self.children.try_send(child) {
            Ok(()) => Ok(id),
            Err(_) => Err(SupervisorClosed),
        }
    }
}

/// Run a child on a worker. After an abort, wait until the task is gone.
async fn run_spawned<E, F>(spawner: Spawner, child: F, aborted: CancellationToken) -> Result<(), E>
where
    E: From<JoinError> + Send + 'static,
    F: Future<Output = Result<(), E>> + Send + 'static,
{
    let admitted = either(aborted.cancelled(), spawner.spawn_wait(child)).await;
    let Either::Right(Ok(task)) = admitted else {
        return Err(JoinError::from(crate::Cancelled).into());
    };
    spawned::watch(task, &aborted, JoinError::try_into_panic).await
}

impl<T: Send + 'static> spawned::Abortable for RemoteTask<T> {
    fn abort(&self) {
        RemoteTask::abort(self);
    }
}

/// Runs children together and stops them together.
///
/// Each child has its own policy, restart limit and backoff. If a child
/// restarts, [Strategy] decides which siblings are stopped and started again
/// with it. Siblings are cancelled in reverse order, all at once. After the
/// last one has stopped and the delay has passed, the group starts in order.
/// Such restarts count in the reports but not against the limits of the
/// siblings.
///
/// A child that ends as [Reason::Failed] or [Reason::Exhausted] stops the
/// whole supervisor. A completed child does not affect its siblings.
///
/// Children must be `Send`, so that the supervisor can run on any executor.
/// Use [supervise] for others.
pub struct Supervisor<E, C = Monotonic> {
    shutdown: CancellationToken,
    clock: C,
    strategy: Strategy,
    handle: SupervisorHandle<E>,
    added: mpsc::Receiver<NewChild<E>>,
    on_restart: Option<OnRestart<E>>,
}

impl<E: Send + 'static> Supervisor<E> {
    /// Create a supervisor that stops when `shutdown` is cancelled. The
    /// supervisor itself never cancels that token.
    pub fn new(shutdown: CancellationToken) -> Self {
        Self::with_clock(shutdown, Monotonic::new())
    }
}

impl<E, C> Supervisor<E, C>
where
    E: Send + 'static,
    C: Clock<Sleep: Send> + Clone + Send + Sync + 'static,
{
    /// Like [new](Supervisor::new) on the given clock.
    pub fn with_clock(shutdown: CancellationToken, clock: C) -> Self {
        let (children, added) = mpsc::unbounded();
        Self {
            shutdown,
            clock,
            strategy: Strategy::default(),
            handle: SupervisorHandle {
                children,
                next: Arc::default(),
            },
            added,
            on_restart: None,
        }
    }

    /// Call this whenever a child will be restarted because its own run ended.
    ///
    /// Reports only contain the last run. This sees every one before, so a
    /// service can log failures and count restarts while it runs. Siblings
    /// restarted with that child are not announced. The end of a child goes to
    /// [run_with](Self::run_with) instead. The callback must not block. If it
    /// panics, the supervisor unwinds and its children are dropped.
    pub fn on_restart(
        mut self,
        callback: impl FnMut(ChildId, Restarting<'_, E>) + Send + 'static,
    ) -> Self {
        self.on_restart = Some(Box::new(callback));
        self
    }

    /// Choose which children restart together.
    pub fn strategy(mut self, strategy: Strategy) -> Self {
        self.strategy = strategy;
        self
    }

    /// A handle that adds children, before or during [run](Self::run).
    pub fn handle(&self) -> SupervisorHandle<E> {
        self.handle.clone()
    }

    /// Add a child that [run](Self::run) starts. See [SupervisorHandle::add].
    pub fn add<S, F>(&self, spec: ChildSpec, start: S) -> ChildId
    where
        S: FnMut(CancellationToken) -> F + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
    {
        let added = self.handle.add(spec, start);
        added.expect("the queue is open before run")
    }

    /// Add a child with an abort hook. See [SupervisorHandle::add_abortable].
    pub fn add_abortable<S, F, A>(&self, spec: ChildSpec, start: S) -> ChildId
    where
        S: FnMut(CancellationToken) -> (F, A) + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
        A: FnOnce() + Send + 'static,
    {
        let added = self.handle.add_abortable(spec, start);
        added.expect("the queue is open before run")
    }

    /// Add a child whose runs are tasks. See [SupervisorHandle::add_spawned].
    pub fn add_spawned<S, F>(&self, spec: ChildSpec, spawner: &Spawner, start: S) -> ChildId
    where
        S: FnMut(CancellationToken) -> F + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
        E: From<JoinError>,
    {
        let added = self.handle.add_spawned(spec, spawner, start);
        added.expect("the queue is open before run")
    }

    /// Run until every child has ended and no [handle](Self::handle) is left,
    /// or until shutdown. Return reports in the order in which children ended.
    ///
    /// All reports are kept until the end. Use [run_with](Self::run_with) for
    /// a supervisor that handles many short children. The same rules apply
    /// when the returned future is dropped.
    pub async fn run(self) -> Vec<(ChildId, Report<E>)> {
        let mut reports = crate::runtime::Collected(Vec::new());
        self.run_with(|id, report| reports.0.push((id, report)))
            .await;
        reports.into_vec()
    }

    /// Like [run](Self::run), but pass each report to `on_exit` as soon as
    /// the child has ended.
    ///
    /// Dropping the returned future cancels the tokens of all children in
    /// reverse order and drops the runs. It does not wait, enforce the grace
    /// period or call abort hooks.
    pub async fn run_with(self, mut on_exit: impl FnMut(ChildId, Report<E>)) {
        let Self {
            shutdown,
            clock,
            strategy,
            handle,
            mut added,
            on_restart,
        } = self;
        // Only handles outside keep the queue open.
        drop(handle);
        let mut group = Group {
            clock,
            strategy,
            children: BTreeMap::new(),
            runs: FutureSet::new(),
            ended: crate::runtime::Collected(Vec::new()),
            on_restart,
            closing: false,
            ending: CancellationToken::new(),
        };
        let mut open = true;
        loop {
            if group.closing && open {
                open = false;
                added.close();
                while let Ok(child) = added.try_recv() {
                    let report = Progress::new().finish(Reason::Shutdown);
                    group.ended.0.push((child.id, report));
                }
            }
            group.start_due();
            // Keep the rest contained if the callback panics.
            group.ended.0.reverse();
            while let Some((id, report)) = group.ended.0.pop() {
                on_exit(id, report);
            }
            if group.children.is_empty() && !open {
                return;
            }
            let wake = group.next_start();
            // Runs come last. A child that spends every budget must not
            // block shutdown or new children.
            crate::select! {
                () = shutdown.cancelled(), if !group.closing => group.close(),
                child = added.recv(), if open => match child {
                    Ok(child) => group.insert(child),
                    Err(_) => open = false,
                },
                _ = group.clock.sleep_until(wake.unwrap_or_default()), if wake.is_some() => {}
                Some((id, end)) = group.runs.next() => group.finish(id, end),
            }
        }
    }
}

enum Phase {
    /// Not running. Start at this time.
    Waiting(Duration),
    Running {
        stop: CancellationToken,
        since: Duration,
    },
    /// Cancelled by the supervisor and not finished yet.
    Stopping,
}

struct Child<E> {
    spec: ChildSpec,
    start: Member<BoxStart<E>>,
    history: History,
    progress: Progress<E>,
    phase: Phase,
}
impl<E> Child<E> {
    fn stop(&mut self) {
        if let Phase::Running { stop, .. } = &self.phase {
            let stop = stop.clone();
            self.phase = Phase::Stopping;
            stop.cancel();
        }
    }
}

type Run<E> = Pin<Box<dyn Future<Output = (ChildId, RunEnd<E>)> + Send>>;

/// The children of a running supervisor. An ended child is removed.
struct Group<E, C> {
    clock: C,
    strategy: Strategy,
    children: BTreeMap<ChildId, Child<E>>,
    runs: FutureSet<Run<E>>,
    ended: crate::runtime::Collected<(ChildId, Report<E>)>,
    on_restart: Option<OnRestart<E>>,
    closing: bool,
    /// Tells the runs about `closing`.
    ending: CancellationToken,
}

impl<E, C> Drop for Group<E, C> {
    fn drop(&mut self) {
        for child in self.children.values_mut().rev() {
            child.stop();
        }
    }
}

impl<E, C> Group<E, C>
where
    E: Send + 'static,
    C: Clock<Sleep: Send> + Clone + Send + Sync + 'static,
{
    fn insert(&mut self, new: NewChild<E>) {
        let child = Child {
            spec: new.spec,
            start: new.start,
            history: History::default(),
            progress: Progress::new(),
            phase: Phase::Waiting(self.clock.now()),
        };
        self.children.insert(new.id, child);
    }

    /// The time of the next start, if nothing else has to happen first.
    fn next_start(&self) -> Option<Duration> {
        let times = self
            .children
            .values()
            .filter_map(|child| match child.phase {
                Phase::Waiting(at) => Some(at),
                _ => None,
            });
        if self.strategy == Strategy::OneForOne {
            return times.min();
        }
        // The group starts together, after the last member has stopped.
        let stopping = |child: &Child<E>| matches!(child.phase, Phase::Stopping);
        if self.children.values().any(stopping) {
            return None;
        }
        times.max()
    }

    fn start_due(&mut self) {
        let now = self.clock.now();
        if self.next_start().is_none_or(|at| at > now) {
            return;
        }
        let one_for_one = self.strategy == Strategy::OneForOne;
        for (id, child) in &mut self.children {
            match child.phase {
                Phase::Waiting(at) if at <= now || !one_for_one => {}
                _ => continue,
            }
            child.progress.restart();
            let stop = CancellationToken::new();
            child.phase = Phase::Running {
                stop: stop.clone(),
                since: now,
            };
            let start = child.start.0.as_mut().unwrap();
            let started = caught(|| start(stop.clone()));
            let (id, clock, spec) = (*id, self.clock.clone(), child.spec);
            let ending = self.ending.clone();
            self.runs.push(Box::pin(async move {
                (id, run_once(&clock, &stop, &ending, spec, started).await)
            }));
        }
    }

    fn end(&mut self, id: ChildId, reason: Reason) {
        if let Some(child) = self.children.remove(&id) {
            self.ended.0.push((id, child.progress.finish(reason)));
        }
    }

    /// Handle the end of a run.
    fn finish(&mut self, id: ChildId, end: RunEnd<E>) {
        let now = self.clock.now();
        let Some(child) = self.children.get_mut(&id) else {
            return;
        };
        let failed = end.result.is_err();
        child.progress.record(end);
        let next = match child.phase {
            Phase::Running { since, .. } => child.history.next(&child.spec, failed, since, now),
            _ if self.closing => Err(Reason::Shutdown),
            _ if child.spec.restart == Restart::Never => Err(Reason::Stopped),
            // Stopped with its group, which decides when to start.
            _ => {
                child.phase = Phase::Waiting(now);
                return;
            }
        };
        match next {
            Ok(at) => {
                child.phase = Phase::Waiting(at);
                if let (Some(callback), Some(last)) = (&mut self.on_restart, &child.progress.last.0)
                {
                    let event = Restarting {
                        last,
                        restarts: child.progress.restarts,
                        delay: at.saturating_sub(now),
                    };
                    callback(id, event);
                }
                let first = match self.strategy {
                    Strategy::OneForOne => return,
                    Strategy::OneForAll => ChildId(0),
                    Strategy::RestForOne => id,
                };
                for child in self.children.range_mut(first..).rev() {
                    child.1.stop();
                }
            }
            Err(reason) => {
                self.end(id, reason);
                if matches!(reason, Reason::Failed | Reason::Exhausted) {
                    self.close();
                }
            }
        }
    }

    /// Stop everything and start nothing anymore.
    fn close(&mut self) {
        self.closing = true;
        let mut idle = Vec::new();
        for (id, child) in self.children.iter_mut().rev() {
            match child.phase {
                Phase::Waiting(_) => idle.push(*id),
                _ => child.stop(),
            }
        }
        for id in idle {
            self.end(id, Reason::Shutdown);
        }
        self.ending.cancel();
    }
}
