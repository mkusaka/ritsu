//! Bounded submission to the moving task core.
use crate::{
    blocking::isolated,
    moving_core::{runtime as engine, task},
};
use std::{
    collections::VecDeque,
    fmt,
    future::Future,
    io,
    pin::Pin,
    sync::{
        atomic::{fence, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};
mod builder;
pub(crate) mod children;
mod join_error;
mod shield;
mod spawn_error;
mod vacancy;
mod wait_body;
pub use builder::RuntimeBuilder;
pub use join_error::JoinError;
pub use shield::DetachOnDrop;
pub use spawn_error::{SpawnError, SpawnErrorKind};
pub use task::AbortHandle;
///
/// Returned by [`Spawner::current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoRuntime;

impl fmt::Display for NoRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not called from a runtime worker or Runtime::block_on")
    }
}

impl std::error::Error for NoRuntime {}
/// A worker thread that was still busy when a bounded shutdown gave up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWorker {
    index: usize,
    #[cfg(feature = "diagnostics")]
    task: Option<&'static str>,
}

impl RunningWorker {
    /// The zero-based worker index, as in
    /// [`Spawner::spawn_on`](Spawner::spawn_on). The thread name ends
    /// with it.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The innermost future being polled or destroyed that was wrapped with
    /// [`diagnostics::instrument`](crate::diagnostics::instrument).
    #[cfg(feature = "diagnostics")]
    pub fn task_name(&self) -> Option<&'static str> {
        self.task
    }
}

impl fmt::Display for RunningWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "worker {}", self.index)?;
        #[cfg(feature = "diagnostics")]
        if let Some(name) = self.task {
            write!(f, " in {name:?}")?;
        }
        Ok(())
    }
}

/// Some worker threads did not stop in time and were left behind.
///
/// Returned by [`Runtime::shutdown_timeout`] and
/// [`Runtime::shutdown_graceful`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShutdownTimeout(Vec<RunningWorker>);

impl ShutdownTimeout {
    /// The workers still running at the deadline, by ascending index. Never
    /// empty. Each may have stopped since.
    pub fn workers(&self) -> &[RunningWorker] {
        &self.0
    }
}

impl fmt::Display for ShutdownTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("still running after shutdown: ")?;
        for (i, worker) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            worker.fmt(f)?;
        }
        Ok(())
    }
}

impl std::error::Error for ShutdownTimeout {}

impl From<engine::Stuck> for ShutdownTimeout {
    fn from(stuck: engine::Stuck) -> Self {
        #[cfg(feature = "diagnostics")]
        let mut names = stuck.task_names.into_iter();
        Self(
            stuck
                .workers
                .into_iter()
                .map(|index| RunningWorker {
                    index,
                    #[cfg(feature = "diagnostics")]
                    task: names.next().expect("one name per stuck worker"),
                })
                .collect(),
        )
    }
}
/// A handle cancels its task on drop unless detached.
#[must_use = "dropping the handle requests cancellation"]
pub struct RemoteTask<T>(task::Handle<T>);
impl<T> fmt::Debug for RemoteTask<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> RemoteTask<T> {
    /// Request cancellation through a weak reference.
    pub fn abort_handle(&self) -> AbortHandle {
        self.0.abort_handle()
    }
    /// Equivalent to `abort_handle`; neither retains a live future.
    pub fn compact_abort_handle(&mut self) -> AbortHandle {
        self.abort_handle()
    }
    /// Request cancellation without waiting for the current poll.
    pub fn abort(&self) {
        self.0.abort()
    }
    /// Leave the task running when this handle goes away.
    pub fn detach(self) {
        self.0.detach()
    }
}
impl<T> Future for RemoteTask<T> {
    type Output = Result<T, JoinError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx).map_err(|error| match error {
            task::JoinError::Panicked(panic) => panic,
            _ => JoinError::cancelled(),
        })
    }
}
macro_rules! runtime_items { ($($i:item)*) => { $($i)* }; }
include!("cleanup_steps.rs");
collection_steps!(runtime_items);

pub(crate) struct Collected<T>(pub(crate) Vec<T>);

impl<T> Collected<T> {
    pub(crate) fn into_vec(mut self) -> Vec<T> {
        take_collected(&mut self.0)
    }
}

impl<T> Drop for Collected<T> {
    fn drop(&mut self) {
        retire_collected(take_collected(&mut self.0), discard);
    }
}

fn discard<T>(value: T) {
    let _ = isolated(|| drop(value));
}

// Public waits are notified to retry, not promised a seat. The candidate's
// reserving alternative is Spawner::retry_seat; adopting it changes this adapter.
#[derive(Default)]
pub(crate) struct RetryAdmission(Arc<vacancy::Vacancy>);

impl RetryAdmission {
    async fn wait(&self, spawner: &engine::Spawner) -> Result<engine::Seat, SpawnErrorKind> {
        crate::coop::checkpoint().await;
        if let Some(seat) = spawner.try_seat() {
            return Ok(seat);
        }
        let mut ticket = vacancy::Ticket::new(self.0.clone());
        std::future::poll_fn(|cx| {
            ticket.register(cx.waker().clone());
            if let Some(seat) = spawner.try_seat() {
                Poll::Ready(Ok(seat))
            } else if !spawner.is_open() {
                Poll::Ready(Err(SpawnErrorKind::Closed))
            } else {
                Poll::Pending
            }
        })
        .await
    }

    pub(crate) fn released(&self) -> task::Later {
        // Pairs with registration before the scan, even on the per-part stock path.
        fence(Ordering::SeqCst);
        (!self.0.is_empty())
            .then(|| Waker::from(self.0.clone()))
            .into_iter()
            .collect()
    }

    pub(crate) fn closed(&self) -> task::Later {
        self.0.closed_wakers().collect()
    }
}

impl Wake for vacancy::Vacancy {
    fn wake(self: Arc<Self>) {
        self.offered();
    }
}

/// A clonable reference to the runtime's queues.
#[derive(Clone)]
pub struct Spawner(engine::Spawner);
impl Spawner {
    /// Return the spawner of the current worker or enclosing block_on.
    pub fn current() -> Result<Self, NoRuntime> {
        engine::Spawner::entered().map(Self).ok_or(NoRuntime)
    }
    /// Count tasks on all worker rolls, sampled one after another.
    pub fn outstanding_tasks(&self) -> usize {
        (0..self.0.workers())
            .filter_map(|i| self.outstanding_on(i))
            .sum()
    }
    /// Count tasks listed here, including those executing elsewhere.
    pub fn outstanding_on(&self, worker: usize) -> Option<usize> {
        self.0.listed(worker)
    }
    /// Create a collection of owned children, joined as they finish.
    pub fn join_set<T>(&self) -> JoinSet<T> {
        JoinSet::new(self.clone())
    }

    /// Create a cancellation group of owned children with a common output type.
    pub fn group<T>(&self) -> TaskGroup<T> {
        TaskGroup {
            spawner: self.clone(),
            children: VecDeque::new(),
        }
    }

    /// Submit or recover the unpolled future. Capacity is shared across workers.
    pub fn spawn<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let Some(seat) = self.0.try_seat() else {
            return Err(SpawnError::new(
                if self.0.is_open() {
                    SpawnErrorKind::Full
                } else {
                    SpawnErrorKind::Closed
                },
                future,
            ));
        };
        self.0
            .submit(future, seat)
            .map(RemoteTask)
            .map_err(|f| SpawnError::new(SpawnErrorKind::Closed, f))
    }
    /// Wait for room. The caller keeps its own place while waiting.
    pub fn spawn_wait<F>(
        &self,
        future: F,
    ) -> impl Future<Output = Result<RemoteTask<F::Output>, SpawnError<F>>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.wait(None, future)
    }
    fn wait<F>(
        &self,
        worker: Option<usize>,
        future: F,
    ) -> impl Future<Output = Result<RemoteTask<F::Output>, SpawnError<F>>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let seat = async move {
            if worker.is_some_and(|i| i >= self.0.workers()) {
                return Err(SpawnErrorKind::InvalidWorker);
            }
            self.0.public_admission().wait(&self.0).await
        };
        wait_body::wait_with_body(seat, future, move |seat, body| {
            self.0
                .submit(body, seat)
                .map(RemoteTask)
                .map_err(|f| SpawnError::new(SpawnErrorKind::Closed, f))
        })
    }
    /// Validate the index, without pinning the task to that worker.
    pub fn spawn_on<F>(
        &self,
        worker: usize,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        if worker >= self.0.workers() {
            return Err(SpawnError::new(SpawnErrorKind::InvalidWorker, future));
        }
        self.spawn(future)
    }
    /// Validate the index, without pinning the task to that worker.
    pub fn spawn_preferred<F>(
        &self,
        worker: usize,
        future: F,
    ) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        if worker >= self.0.workers() {
            return Err(SpawnError::new(SpawnErrorKind::InvalidWorker, future));
        }
        self.spawn(future)
    }
    /// Validate the index, without pinning the task to that worker.
    pub fn spawn_on_wait<F>(
        &self,
        worker: usize,
        future: F,
    ) -> impl Future<Output = Result<RemoteTask<F::Output>, SpawnError<F>>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.wait(Some(worker), future)
    }
    /// Validate the index, without pinning the task to that worker.
    pub fn spawn_preferred_wait<F>(
        &self,
        worker: usize,
        future: F,
    ) -> impl Future<Output = Result<RemoteTask<F::Output>, SpawnError<F>>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.wait(Some(worker), future)
    }
}
/// A pool of up to 64 workers sharing one admission limit.
pub struct Runtime {
    inner: engine::Runtime,
    spawner: Spawner,
}
impl Runtime {
    /// Start workers sharing a limit of workers times capacity. See [`Self::builder`] for other options.
    pub fn new(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::builder()
            .workers(workers)
            .capacity(capacity_per_worker)
            .build()
    }

    /// Compatibility spelling of [`Runtime::new`].
    pub fn with_work_stealing(workers: usize, capacity_per_worker: usize) -> io::Result<Self> {
        Self::builder()
            .workers(workers)
            .capacity(capacity_per_worker)
            .work_stealing(true)
            .build()
    }

    /// Configure a runtime. Same as [`RuntimeBuilder::new`].
    pub fn builder() -> RuntimeBuilder {
        RuntimeBuilder::new()
    }

    fn start(config: RuntimeBuilder) -> io::Result<Self> {
        let limit = config
            .workers
            .checked_mul(config.capacity)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "capacity overflow"))?;
        let inner = engine::Builder::new(config.workers)
            .thread_name(config.name)
            .limit(limit)
            .build()?;
        let spawner = Spawner(inner.spawner());
        Ok(Self { inner, spawner })
    }
    /// Number of workers capable of polling native sockets.
    pub fn polling_workers(&self) -> usize {
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            self.spawner.0.workers()
        } else {
            0
        }
    }
    /// Number of tasks that hold capacity. See [`Spawner::outstanding_tasks`].
    pub fn outstanding_tasks(&self) -> usize {
        self.spawner.outstanding_tasks()
    }

    /// Return a clonable submission endpoint for arbitrary threads.
    pub fn spawner(&self) -> Spawner {
        self.spawner.clone()
    }

    /// Submit a future without waiting for capacity. A rejected future is
    /// returned in the error.
    pub fn spawn<F>(&self, future: F) -> Result<RemoteTask<F::Output>, SpawnError<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn(future)
    }

    /// Submit a future, waiting for capacity. See [`Spawner::spawn_wait`].
    pub fn spawn_wait<F>(
        &self,
        future: F,
    ) -> impl Future<Output = Result<RemoteTask<F::Output>, SpawnError<F>>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn_wait(future)
    }
    /// Drive a borrowing root on this thread. Panics on a worker of this runtime.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        assert!(
            self.inner.own_worker().is_none(),
            "Runtime::block_on called on a worker of the same runtime"
        );
        self.inner.block_on(future)
    }
    /// Create a collection of owned children, joined as they finish.
    pub fn join_set<T>(&self) -> JoinSet<T> {
        self.spawner.join_set()
    }

    /// Create a cancellation group of owned children with a common output type.
    pub fn group<T>(&self) -> TaskGroup<T> {
        self.spawner.group()
    }
    /// Cancel outstanding work and wait for workers other than the caller.
    pub fn shutdown(self) {
        drop(self.inner)
    }
    /// Cancel work and report workers still busy at the deadline.
    pub fn shutdown_timeout(self, limit: Duration) -> Result<(), ShutdownTimeout> {
        self.inner.shutdown(limit).map_err(Into::into)
    }
    /// Request cancellation without waiting for the workers.
    pub fn shutdown_background(self) {
        self.inner.shutdown_background()
    }
    /// Close admission and allow a grace period before bounded cancellation.
    pub fn shutdown_graceful(
        self,
        grace: Duration,
        limit: Duration,
    ) -> Result<(), ShutdownTimeout> {
        self.inner
            .shutdown_graceful(grace, limit)
            .map_err(Into::into)
    }
}

/// A scope for owned children. Dropping the group requests cancellation.
/// Await join_all to observe child cleanup.
///
/// The group keeps the result of every finished child until it is joined, and
/// the capacity of the runtime does not limit how many.
pub struct TaskGroup<T> {
    spawner: Spawner,
    children: VecDeque<RemoteTask<T>>,
}

impl<T: Send + 'static> TaskGroup<T> {
    /// Start a child and retain its join handle in the group. A rejected
    /// future is returned in the error and leaves the group unchanged.
    pub fn spawn<F>(&mut self, future: F) -> Result<(), SpawnError<F>>
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.children.push_back(self.spawner.spawn(future)?);
        Ok(())
    }

    /// Start a child, waiting for capacity. See [`Spawner::spawn_wait`].
    ///
    /// Dropping the wait before it completes drops the future and leaves the
    /// group unchanged. Children already in the group keep running.
    pub fn spawn_wait<F>(
        &mut self,
        future: F,
    ) -> impl Future<Output = Result<(), SpawnError<F>>> + use<'_, T, F>
    where
        F: Future<Output = T> + Send + 'static,
    {
        crate::future::map(self.spawner.spawn_wait(future), |child| {
            self.children.push_back(child?);
            Ok(())
        })
    }

    /// Request cancellation for every child without waiting.
    pub fn abort_all(&self) {
        for child in &self.children {
            child.abort();
        }
    }

    /// Number of children whose result has not yet been collected.
    pub fn len(&self) -> usize {
        self.children.len()
    }

    /// Whether every child result has been collected.
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Wait for the oldest child, even when a later child has finished.
    /// Dropping this wait preserves the child and its result.
    pub async fn join_next(&mut self) -> Option<Result<T, JoinError>> {
        let child = self.children.front_mut()?;
        crate::coop::checkpoint().await;
        struct Wait<'a, T: Send + 'static>(&'a mut RemoteTask<T>);
        impl<T: Send + 'static> Drop for Wait<'_, T> {
            fn drop(&mut self) {
                self.0 .0.unregister();
            }
        }
        let result = {
            let wait = Wait(child);
            (&mut *wait.0).await
        };
        // No suspension between consuming the result and retiring its handle.
        drop(verus_async::completion_queue::take_ready(
            &mut self.children,
        ));
        Some(result)
    }

    /// Wait for all remaining children and return results in submission order.
    /// Dropping this wait cancels outstanding children and disposes of each
    /// already collected result under separate panic isolation.
    pub async fn join_all(mut self) -> Vec<Result<T, JoinError>> {
        let mut results = Collected(Vec::with_capacity(self.len()));
        while let Some(result) = self.join_next().await {
            results.0.push(result);
        }
        results.into_vec()
    }
}

mod join_set;
mod ready;
pub use join_set::JoinSet;
