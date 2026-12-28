//! What `JoinSet` does with the handles of its children. It works with any kind of handle,
//! so the task core in `ritsu-core-proto` uses it too.
use super::discard;
use crate::sys::sync::Mutex;
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};
use verus_async::completion_queue::{publish, select, take_ready};
use verus_async::waiter::claim;
use verus_memory::{Arena, Key};

/// The handle of a child in a [`ReadySet`].
pub trait Member {
    /// What the child leaves.
    type Output;
    /// Take the output, or keep what `make` returns and signal it once as soon as the
    /// output is there.
    fn poll_member(&mut self, make: impl FnOnce() -> Completion) -> Poll<Self::Output>;
}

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

/// Installed once for a pending child. Only its end can signal this. Withdrawal drops it
/// without publishing. No child retains the parent waker.
pub struct Completion {
    key: Key,
    ready: Arc<Ready>,
}
impl Completion {
    /// The output of the child can be taken.
    pub fn signal(self) {
        self.ready.push(self.key);
    }
}

/// For handles that keep a waker. It must be called once at most.
impl Wake for Completion {
    fn wake(self: Arc<Self>) {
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

/// Children that are joined as they finish. A key never names a later child.
pub struct ReadySet<H> {
    tasks: Arena<H>,
    ready: Arc<Ready>,
}
impl<H> Default for ReadySet<H> {
    fn default() -> Self {
        Self {
            tasks: Arena::new(),
            ready: Arc::default(),
        }
    }
}
impl<H> ReadySet<H> {
    /// Children whose output was not returned.
    pub fn len(&self) -> usize {
        self.tasks.len()
    }
    /// Whether every output was returned.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }
    /// Add a child.
    pub fn insert(&mut self, task: H) -> Key {
        let key = self.tasks.insert(task);
        self.ready.push(key);
        key
    }
    /// The handle of a child that was not joined.
    pub fn get(&self, key: Key) -> Option<&H> {
        self.tasks.get(key)
    }
    /// As [`Self::get`].
    pub fn get_mut(&mut self, key: Key) -> Option<&mut H> {
        self.tasks.get_mut(key)
    }
    /// The handles of all children that were not joined.
    pub fn values(&self) -> impl Iterator<Item = &H> {
        self.tasks.values()
    }
}
impl<H: Member> ReadySet<H> {
    /// Wait for any child to finish. None if the set is empty. Dropping the wait loses no
    /// child and no output.
    pub async fn join_next(&mut self) -> Option<(Key, H::Output)> {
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
