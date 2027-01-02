use super::{
    children::{Completion, Member, ReadySet},
    *,
};
use verus_memory::Key;

impl Observer for Completion {
    fn signal(self) {
        Completion::signal(self);
    }
}
impl<T> Member for reply::Handle<T, Completion> {
    type Output = Result<T, JoinError>;
    fn poll_member(&mut self, make: impl FnOnce() -> Completion) -> Poll<Self::Output> {
        reply::Handle::poll_member(self, make)
    }
}

/// An opaque identifier for a child in a [`JoinSet`]. A key is valid only in
/// the set that issued it, until that child is joined.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct JoinKey(Key);

/// A cancellation-safe collection. Simultaneously ready children have
/// no ordering guarantee. Dropping the set aborts its remaining children.
///
/// The set keeps the result of every finished child until `join_next` returns it,
/// and the capacity of the runtime does not limit how many.
pub struct JoinSet<T> {
    spawner: Spawner,
    tasks: ReadySet<reply::Handle<T, Completion>>,
}
impl<T> JoinSet<T> {
    pub(super) fn new(spawner: Spawner) -> Self {
        Self {
            spawner,
            tasks: ReadySet::default(),
        }
    }
}
impl<T: Send + 'static> JoinSet<T> {
    /// Number of children whose result has not been returned.
    pub fn len(&self) -> usize {
        self.tasks.len()
    }
    /// Whether every child result has been returned.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }
    /// Start a child and return its key. A rejected future is returned in
    /// the error and leaves the set unchanged.
    pub fn spawn<F>(&mut self, future: F) -> Result<JoinKey, SpawnError<F>>
    where
        F: Future<Output = T> + Send + 'static,
    {
        Ok(JoinKey(
            self.tasks.insert(self.spawner.spawn_observed(future)?),
        ))
    }
    /// Start a child, waiting for capacity. See [`Spawner::spawn_wait`].
    ///
    /// Dropping the wait before it completes drops the future and leaves the
    /// set unchanged. A child that finished but was not joined does not hold
    /// capacity.
    pub fn spawn_wait<F>(
        &mut self,
        future: F,
    ) -> impl Future<Output = Result<JoinKey, SpawnError<F>>> + use<'_, T, F>
    where
        F: Future<Output = T> + Send + 'static,
    {
        let admission = self.spawner.spawn_observed_wait(future);
        crate::future::map(admission, |task| Ok(JoinKey(self.tasks.insert(task?))))
    }
    /// Split off a cancellation right for one child. Unknown or already
    /// joined keys return None.
    pub fn abort_handle(&self, key: JoinKey) -> Option<AbortHandle> {
        self.tasks.get(key.0).map(reply::Handle::abort_handle)
    }
    /// See RemoteTask::compact_abort_handle. Unknown or retired keys return None.
    pub fn compact_abort_handle(&mut self, key: JoinKey) -> Option<AbortHandle> {
        self.tasks
            .get_mut(key.0)
            .map(reply::Handle::compact_abort_handle)
    }
    /// Request cancellation for every child without waiting. Each still
    /// yields one result from join_next, once it has been destroyed. A child
    /// that blocks its worker cannot be destroyed, so bound that wait with a
    /// [timeout](crate::time::timeout) and leave it behind by dropping the set.
    pub fn abort_all(&self) {
        for task in self.tasks.values() {
            task.abort();
        }
    }
    /// Wait for any child to finish and return its key and result. Returns
    /// None once the set is empty. Dropping this wait keeps every child and
    /// every result in the set.
    pub fn join_next(
        &mut self,
    ) -> impl Future<Output = Option<(JoinKey, Result<T, JoinError>)>> + use<'_, T> {
        crate::future::map(self.tasks.join_next(), |joined| {
            joined.map(|(key, result)| (JoinKey(key), result))
        })
    }
}
