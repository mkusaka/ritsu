//! Shared control and join state. The observer can only reach the pair.
use super::*;
use verus_async::{
    join::{finish, observe, Slot},
    remote::{arm, disarm, withdraw},
};

struct Pair<T> {
    worker: Option<Option<Waker>>,
    result: Slot<Result<T, Cancelled>, Waker>,
}
type Shared<T> = Arc<Mutex<Pair<T>>>;
trait Receipt<T>: Cancel + Send + Sync {
    fn state(&self) -> &Mutex<Pair<T>>;
}
impl<T: Send> Receipt<T> for Mutex<Pair<T>> {
    fn state(&self) -> &Mutex<Pair<T>> {
        self
    }
}
fn empty<T>() -> Mutex<Pair<T>> {
    Mutex::new(Pair {
        worker: Some(None),
        result: Slot::Waiting(None),
    })
}
fn begin<T>(pair: &Mutex<Pair<T>>, cx: &Context<'_>) -> bool {
    let next = cx.waker().clone();
    let (poll, old) = arm(&mut pair.lock().unwrap().worker, next);
    drop(old);
    poll
}
fn resolve<T>(shared: &Mutex<Pair<T>>, value: Result<T, Cancelled>) {
    let mut pair = shared.lock().unwrap();
    let old = disarm(&mut pair.worker);
    let outcome = finish(&mut pair.result, value);
    drop(pair);
    drop(old);
    if let Ok(Some(waiter)) = outcome {
        waiter.wake();
    }
}
#[cfg(target_has_atomic = "64")]
mod inline;
#[cfg(target_has_atomic = "64")]
pub(crate) use inline::Inline;

pub(super) fn pair<T: Send + 'static>() -> (Completion<T>, RemoteTask<T>) {
    let shared = Arc::new(empty());
    (Completion(Some(shared.clone())), RemoteTask(shared))
}

// This field must follow the payload and reservation in Submitted.
// Unwind, never-polled shutdown and cancellation all take this drop path.
pub(super) struct Completion<T>(Option<Shared<T>>);
impl<T> Completion<T> {
    pub(super) fn begin(&self, cx: &Context<'_>) -> bool {
        begin(self.0.as_ref().unwrap(), cx)
    }
    pub(super) fn resolve(&mut self, value: Result<T, Cancelled>) {
        let Some(shared) = self.0.take() else { return };
        resolve(&shared, value);
    }
}
impl<T> Drop for Completion<T> {
    fn drop(&mut self) {
        self.resolve(Err(Cancelled));
    }
}

/// A cross-thread join handle. Dropping it withdraws observation and requests cancellation.
#[must_use = "keep the handle until completion or the task will be cancelled"]
pub struct RemoteTask<T>(Arc<dyn Receipt<T>>);

trait Cancel {
    fn request(&self);
}
impl<T> Cancel for Mutex<Pair<T>> {
    fn request(&self) {
        let waiter = disarm(&mut self.lock().unwrap().worker);
        if let Some(waker) = waiter {
            waker.wake();
        }
    }
}

/// A weak cancellation right. This cannot keep an abandoned job running.
#[derive(Clone)]
pub struct AbortHandle(Weak<dyn Cancel + Send + Sync>);
impl AbortHandle {
    pub fn abort(&self) {
        if let Some(shared) = self.0.upgrade() {
            shared.request();
        }
    }
}

impl<T> RemoteTask<T> {
    /// Splitting cancellation does not allocate or retain the payload.
    pub fn abort_handle(&self) -> AbortHandle
    where
        T: Send + 'static,
    {
        let weak = Arc::downgrade(&self.0);
        AbortHandle(weak)
    }
    /// Request cancellation on the owner. A running poll may still complete.
    pub fn abort(&self) {
        self.0.request();
    }
}

impl<T> Drop for RemoteTask<T> {
    fn drop(&mut self) {
        let mut pair = self.0.state().lock().unwrap();
        let waiter = disarm(&mut pair.worker);
        let previous = withdraw(&mut pair.result);
        drop(pair);
        if let Some(waker) = waiter {
            waker.wake();
        }
        drop(previous);
    }
}
impl<T> Future for RemoteTask<T> {
    type Output = Result<T, Cancelled>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let wake = cx.waker().clone();
        let (previous, unused) = observe(&mut self.0.state().lock().unwrap().result, Some(wake));
        drop(unused);
        match previous {
            Slot::Waiting(_) => Poll::Pending,
            Slot::Finished(result) => Poll::Ready(result),
            Slot::Taken => Poll::Ready(Err(Cancelled)),
        }
    }
}
