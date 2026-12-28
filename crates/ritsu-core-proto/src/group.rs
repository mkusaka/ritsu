//! Children that end with their owner: [`JoinSet`], [`TaskGroup`] and [`DetachOnDrop`]. Names
//! and meaning are those of `ritsu::runtime`. A spawn cannot fail here, so it returns no
//! error. After the end of the runtime a child is cancelled at once.
use crate::{
    base::{checkpoint, Completion, Member, ReadySet},
    runtime::{Runtime, Spawner},
    task::{discard, AbortHandle, Handle, JoinError},
};
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

pub use crate::base::Key;
/// For the specification in tests/group_check.rs, which has no workers. A checker sees the lock.
#[doc(hidden)]
pub use crate::{base::ReadySet as Set, sys::sync::Mutex as Lock};

impl<T> Member for Handle<T> {
    type Output = Result<T, JoinError>;
    fn poll_member(&mut self, make: impl FnOnce() -> Completion) -> Poll<Self::Output> {
        // A child that has ended needs no allocation for its waker.
        let waker = match self.is_finished() {
            true => Waker::noop().clone(),
            false => Waker::from(Arc::new(make())),
        };
        Pin::new(self).poll(&mut Context::from_waker(&waker))
    }
}

/// Children that are joined as they finish. Those that are ready at the same time come in no
/// particular order. Dropping the set aborts the remaining ones.
pub struct JoinSet<T> {
    spawner: Spawner,
    tasks: ReadySet<Handle<T>>,
}

impl<T: Send + 'static> JoinSet<T> {
    /// Children whose result was not returned.
    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    /// Whether every result was returned.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Start a child. Its key never names another one, also after it was joined.
    pub fn spawn<F>(&mut self, future: F) -> Key
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.add(self.spawner.spawn(future))
    }

    /// Start a child as soon as the scope of the running task has room, see
    /// [`Spawner::spawn_wait`]. Dropping the wait drops the future and leaves the set as it was.
    // An async function would store the future twice.
    #[allow(clippy::manual_async_fn)]
    pub fn spawn_wait<F>(&mut self, future: F) -> impl Future<Output = Key> + use<'_, T, F>
    where
        F: Future<Output = T> + Send + 'static,
    {
        async move {
            let task = self.spawner.spawn_wait(future).await;
            self.tasks.insert(task)
        }
    }

    /// Put a task into the set that was started in another way, for example in a scope.
    pub fn add(&mut self, task: Handle<T>) -> Key {
        self.tasks.insert(task)
    }

    /// The right to abort one child. None if it was joined.
    pub fn abort_handle(&self, key: Key) -> Option<AbortHandle> {
        self.tasks.get(key).map(Handle::abort_handle)
    }

    /// Ask for the end of every child without waiting. Each still gives one result to
    /// [`Self::join_next`]. A child that had finished keeps its output.
    pub fn abort_all(&self) {
        self.tasks.values().for_each(Handle::abort);
    }

    /// Wait for any child and return its key and result, or None if the set is empty.
    /// Dropping the wait loses neither a child nor a result.
    pub fn join_next(
        &mut self,
    ) -> impl Future<Output = Option<(Key, Result<T, JoinError>)>> + use<'_, T> {
        self.tasks.join_next()
    }
}

/// Children that are joined in the order in which they were added. Dropping the group aborts
/// the remaining ones.
pub struct TaskGroup<T> {
    spawner: Spawner,
    children: VecDeque<Handle<T>>,
}

impl<T: Send + 'static> TaskGroup<T> {
    /// Children whose result was not returned.
    pub fn len(&self) -> usize {
        self.children.len()
    }

    /// Whether every result was returned.
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Start a child.
    pub fn spawn<F>(&mut self, future: F)
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.add(self.spawner.spawn(future));
    }

    /// Start a child as soon as the scope of the running task has room, see
    /// [`Spawner::spawn_wait`]. Dropping the wait drops the future and leaves the group as it was.
    // An async function would store the future twice.
    #[allow(clippy::manual_async_fn)]
    pub fn spawn_wait<F>(&mut self, future: F) -> impl Future<Output = ()> + use<'_, T, F>
    where
        F: Future<Output = T> + Send + 'static,
    {
        async move {
            let task = self.spawner.spawn_wait(future).await;
            self.children.push_back(task);
        }
    }

    /// Put a task into the group that was started in another way.
    pub fn add(&mut self, task: Handle<T>) {
        self.children.push_back(task);
    }

    /// Ask for the end of every child without waiting.
    pub fn abort_all(&self) {
        self.children.iter().for_each(Handle::abort);
    }

    /// Wait for the oldest child, also if a later one has finished. Dropping the wait loses
    /// neither a child nor a result.
    pub async fn join_next(&mut self) -> Option<Result<T, JoinError>> {
        /// Only the waker of an abandoned wait leaves. The child stays.
        struct Wait<'a, T: Send + 'static>(&'a mut Handle<T>);
        impl<T: Send + 'static> Drop for Wait<'_, T> {
            fn drop(&mut self) {
                self.0.unregister();
            }
        }
        let child = self.children.front_mut()?;
        checkpoint().await;
        let result = {
            let wait = Wait(child);
            (&mut *wait.0).await
        };
        // There is no await between the end of the child and its removal.
        self.children.pop_front();
        Some(result)
    }

    /// Wait for all children. Dropping the wait aborts those that remain and drops each result
    /// that was there, also if the destructor of another one panics.
    pub async fn join_all(mut self) -> Vec<Result<T, JoinError>> {
        struct Results<T>(Vec<T>);
        impl<T> Drop for Results<T> {
            fn drop(&mut self) {
                self.0.drain(..).for_each(discard);
            }
        }
        let mut results = Results(Vec::with_capacity(self.len()));
        while let Some(result) = self.join_next().await {
            results.0.push(result);
        }
        std::mem::take(&mut results.0)
    }
}

/// A handle that lets its task run when it is dropped. See [`Handle::detach_on_drop`].
#[must_use = "await this for the result, or call detach"]
pub struct DetachOnDrop<T>(Option<Handle<T>>);

impl<T> Handle<T> {
    /// Wait for the task without owning it. Dropping the returned handle detaches the task,
    /// while dropping this one would abort it.
    pub fn detach_on_drop(self) -> DetachOnDrop<T> {
        DetachOnDrop(Some(self))
    }
}

impl<T> Future for DetachOnDrop<T> {
    type Output = Result<T, JoinError>;
    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(self.0.as_mut().expect("present until dropped")).poll(context)
    }
}

impl<T> Drop for DetachOnDrop<T> {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.detach();
        }
    }
}

impl Spawner {
    /// A collection of children that are joined as they finish.
    pub fn join_set<T>(&self) -> JoinSet<T> {
        JoinSet {
            spawner: self.clone(),
            tasks: ReadySet::default(),
        }
    }

    /// A collection of children that are joined in order.
    pub fn group<T>(&self) -> TaskGroup<T> {
        TaskGroup {
            spawner: self.clone(),
            children: VecDeque::new(),
        }
    }

    /// Run a section to its end even if the caller is dropped, for steps that must not stop
    /// halfway. It runs as a task of its own and has to own what it uses.
    ///
    /// The section takes a place in the scope of the caller, which keeps its own, and waits for one
    /// if there is none. Dropping the call before that drops the section. Afterwards the section goes
    /// on, and its result is dropped if nobody waits for it. The end of the runtime cuts it off,
    /// and then the caller gets [`JoinError::Cancelled`].
    // An async function would store the section twice.
    #[allow(clippy::manual_async_fn)]
    pub fn shield<F>(
        &self,
        section: F,
    ) -> impl Future<Output = Result<F::Output, JoinError>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        async move { self.spawn_wait(section).await.detach_on_drop().await }
    }
}

impl Runtime {
    /// See [`Spawner::join_set`].
    pub fn join_set<T>(&self) -> JoinSet<T> {
        self.spawner().join_set()
    }

    /// See [`Spawner::group`].
    pub fn group<T>(&self) -> TaskGroup<T> {
        self.spawner().group()
    }
}
