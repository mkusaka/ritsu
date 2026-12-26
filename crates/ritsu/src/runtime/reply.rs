//! One shared control allocation. The job is pinned separately so its
//! owner can poll an arbitrary !Unpin future without locking user code.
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

pub(super) fn pair<T>() -> (Completion<T>, RemoteTask<T>) {
    let shared = Arc::new(Mutex::new(Pair {
        worker: Some(None),
        result: Slot::Waiting(None),
    }));
    (Completion(Some(shared.clone())), RemoteTask(shared))
}

// This field must follow the payload and reservation in Submitted.
// Unwind, never-polled shutdown and cancellation all take this drop path.
pub(super) struct Completion<T>(Option<Shared<T>>);
impl<T> Completion<T> {
    pub(super) fn begin(&self, cx: &Context<'_>) -> bool {
        let next = cx.waker().clone();
        let (poll, old) = arm(&mut self.0.as_ref().unwrap().lock().unwrap().worker, next);
        drop(old);
        poll
    }
    pub(super) fn resolve(&mut self, value: Result<T, Cancelled>) {
        let Some(shared) = self.0.take() else { return };
        let mut pair = shared.lock().unwrap();
        let old = disarm(&mut pair.worker);
        let outcome = finish(&mut pair.result, value);
        drop(pair);
        drop(old);
        if let Ok(Some(waiter)) = outcome {
            waiter.wake();
        }
    }
}
impl<T> Drop for Completion<T> {
    fn drop(&mut self) {
        self.resolve(Err(Cancelled));
    }
}

/// A cross-thread join handle. Dropping it withdraws observation and requests cancellation.
#[must_use = "keep the handle until completion or the task will be cancelled"]
pub struct RemoteTask<T>(Shared<T>);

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
        let mut pair = self.0.lock().unwrap();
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
        let (previous, unused) = observe(&mut self.0.lock().unwrap().result, Some(wake));
        drop(unused);
        match previous {
            Slot::Waiting(_) => Poll::Pending,
            Slot::Finished(result) => Poll::Ready(result),
            Slot::Taken => Poll::Ready(Err(Cancelled)),
        }
    }
}
