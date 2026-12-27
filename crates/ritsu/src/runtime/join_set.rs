use super::*;
use std::collections::VecDeque;
use verus_async::completion_queue::{publish, select, take_ready};
use verus_async::waiter::claim;
use verus_memory::{Arena, Key};

#[derive(Default)]
struct State {
    queue: VecDeque<Key>,
    waiter: Option<Waker>,
}
#[derive(Default)]
struct Ready(Mutex<State>);
impl Ready {
    fn push(&self, key: Key) {
        let waiter = {
            let mut guard = self.0.lock().unwrap();
            let State { queue, waiter } = &mut *guard;
            publish(queue, waiter, key)
        };
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
}

// Installed once for a pending child. Only finish can invoke this waker.
// Withdrawal drops it without publishing. No child retains the parent waker.
struct Completion {
    key: Key,
    ready: Arc<Ready>,
}
impl Observer for Completion {
    fn signal(self) {
        self.ready.push(self.key);
    }
}

struct Next<'a> {
    ready: &'a Ready,
    registered: bool,
}
impl Future for Next<'_> {
    type Output = Key;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Key> {
        let next = cx.waker().clone();
        let (key, retired) = {
            let mut guard = self.ready.0.lock().unwrap();
            let State { queue, waiter } = &mut *guard;
            select(queue, waiter, next)
        };
        self.registered = key.is_none();
        // Once removed, a key must be delivered even if the displaced
        // registration invokes a faulty destructor.
        discard(retired);
        match key {
            Some(key) => Poll::Ready(key),
            None => Poll::Pending,
        }
    }
}
impl Drop for Next<'_> {
    fn drop(&mut self) {
        if self.registered {
            let observer = claim(&mut self.ready.0.lock().unwrap().waiter);
            discard(observer);
        }
    }
}

/// A cancellation-safe collection. Simultaneously ready children have
/// no ordering guarantee. Dropping the set aborts its remaining children.
pub struct JoinSet<T> {
    spawner: Spawner,
    tasks: Arena<reply::Handle<T, Completion>>,
    ready: Arc<Ready>,
}
impl<T> JoinSet<T> {
    pub(super) fn new(spawner: Spawner) -> Self {
        Self {
            spawner,
            tasks: Arena::new(),
            ready: Arc::default(),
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
    pub fn spawn<F>(&mut self, future: F) -> Result<Key, SpawnError<F>>
    where
        F: Future<Output = T> + Send + 'static,
    {
        let key = self.tasks.insert(self.spawner.spawn_observed(future)?);
        self.ready.push(key);
        Ok(key)
    }
    /// Start a child, waiting for capacity. See [`Spawner::spawn_wait`].
    ///
    /// Dropping the wait before it completes drops the future and leaves the
    /// set unchanged. A child that finished but was not joined does not hold
    /// capacity.
    pub fn spawn_wait<F>(
        &mut self,
        future: F,
    ) -> impl Future<Output = Result<Key, SpawnError<F>>> + use<'_, T, F>
    where
        F: Future<Output = T> + Send + 'static,
    {
        let admission = self.spawner.spawn_observed_wait(future);
        crate::future::map(admission, |task| {
            let key = self.tasks.insert(task?);
            self.ready.push(key);
            Ok(key)
        })
    }
    /// Split off a cancellation right for one child. Unknown or already
    /// joined keys return None.
    pub fn abort_handle(&self, key: Key) -> Option<AbortHandle> {
        self.tasks.get(key).map(reply::Handle::abort_handle)
    }
    /// See RemoteTask::compact_abort_handle. Unknown or retired keys return None.
    pub fn compact_abort_handle(&mut self, key: Key) -> Option<AbortHandle> {
        self.tasks
            .get_mut(key)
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
    pub async fn join_next(&mut self) -> Option<(Key, Result<T, JoinError>)> {
        while !self.tasks.is_empty() {
            crate::coop::checkpoint().await;
            // Pop a ready key without cloning the parent waker. On a
            // miss, Next rechecks under the registration lock.
            let available = take_ready(&mut self.ready.0.lock().unwrap().queue);
            let key = match available {
                Some(key) => key,
                None => {
                    Next {
                        ready: &self.ready,
                        registered: false,
                    }
                    .await
                }
            };
            // No suspension between removing a key and either taking its
            // result or installing the sole callback for its next appearance.
            let task = self.tasks.get_mut(key).expect("live join key");
            let result = task.poll_member(|| Completion {
                key,
                ready: self.ready.clone(),
            });
            if let Poll::Ready(result) = result {
                self.tasks.remove(key);
                return Some((key, result));
            }
        }
        None
    }
}
