//! Work that outlives the task waiting for it.
use super::{JoinError, RemoteTask, Spawner};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

/// A join handle that leaves its task running when dropped.
///
/// Call `task.detach_on_drop()` on a [`RemoteTask`] to get this handle.
/// Awaiting it returns the same result as awaiting the original task.
#[must_use = "await this for the result, or call RemoteTask::detach"]
#[derive(Debug)]
pub struct DetachOnDrop<T: Send + 'static>(Option<RemoteTask<T>>);

impl<T: Send + 'static> RemoteTask<T> {
    /// Wait for the task without owning it. Dropping a [`RemoteTask`] cancels
    /// the task. Dropping the returned handle detaches it instead.
    ///
    /// [`Spawner::shield`] waits for admission first. Dropping that wait
    /// before admission drops the section.
    pub fn detach_on_drop(self) -> DetachOnDrop<T> {
        DetachOnDrop(Some(self))
    }
}

impl<T: Send + 'static> Future for DetachOnDrop<T> {
    type Output = Result<T, JoinError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let task = self.0.as_mut().expect("present until dropped");
        Pin::new(task).poll(cx)
    }
}

impl<T: Send + 'static> Drop for DetachOnDrop<T> {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.detach();
        }
    }
}

impl Spawner {
    /// Keep an admitted section running if the caller is dropped.
    ///
    /// Use this for steps that must not stop halfway, such as a rename and
    /// the index update that belongs to it. The section runs as its own task
    /// and must own what it uses. An owned guard, for example from
    /// [`RwLock::write_owned`](crate::sync::RwLock::write_owned), keeps a lock
    /// until the section ends rather than until the caller leaves.
    ///
    /// In Tokio, spawning a task and awaiting its handle has this effect.
    /// Here it does not, because dropping a [`RemoteTask`] cancels the task.
    ///
    /// # Cancellation
    /// Dropping the call before the section was admitted drops the section
    /// without polling it. Afterwards the section continues, and its result is
    /// dropped if nobody waits for it. The section cannot see that the caller
    /// left.
    ///
    /// # Errors
    /// Reports a panic of the section. Reports a cancellation if the runtime
    /// shut down, either before the section started or while it ran.
    /// [`Runtime::shutdown_graceful`](super::Runtime::shutdown_graceful) waits
    /// for admitted sections during grace. Other forms request cancellation
    /// immediately. A poll already running can still finish.
    ///
    /// # Capacity
    /// The section takes a slot like any task and waits for one as
    /// [`Self::spawn_wait`] does. The caller keeps its own slot meanwhile. If
    /// tasks fill the runtime and all of them wait here, none can continue, so
    /// leave room for as many sections as may start at once. See the
    /// [listener task budget](super::Spawner#listener-task-budget).
    ///
    /// Task locals of the caller are not visible in the section.
    ///
    /// ```
    /// use ritsu::{runtime::Spawner, sync::Mutex, Runtime};
    /// use std::sync::Arc;
    ///
    /// let runtime = Runtime::new(2, 8).unwrap();
    /// let pair = Arc::new(Mutex::new((0, 0)));
    /// let sum = runtime.block_on(async {
    ///     let mut pair = pair.clone().lock_owned().await;
    ///     let section = async move {
    ///         pair.0 += 1;
    ///         ritsu::coop::yield_now().await;
    ///         pair.1 += 1;
    ///         pair.0 + pair.1
    ///     };
    ///     Spawner::current().unwrap().shield(section).await
    /// });
    /// assert_eq!(sum, Ok(2));
    /// ```
    pub fn shield<F>(
        &self,
        section: F,
    ) -> impl Future<Output = Result<F::Output, JoinError>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        crate::future::then(self.spawn_wait(section), |task| {
            // Closed is the only reason. The section never started.
            let task = task.ok();
            async move {
                match task {
                    Some(task) => task.detach_on_drop().await,
                    None => Err(JoinError::cancelled()),
                }
            }
        })
    }
}
