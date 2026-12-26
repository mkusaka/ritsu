//! Shared control and join state. The observer can only reach the pair.
use super::*;
use verus_async::{
    join::{finish, observe, Slot},
    remote::{arm, disarm, withdraw},
};

pub(super) trait Observer: Send + 'static {
    fn signal(self);
}
impl Observer for Waker {
    fn signal(self) {
        self.wake();
    }
}

struct Pair<T, O> {
    worker: Option<Option<Waker>>,
    result: Slot<Result<T, Cancelled>, O>,
}
type Shared<T, O> = Arc<Mutex<Pair<T, O>>>;
trait Receipt<T, O>: Cancel + Send + Sync {
    fn state(&self) -> &Mutex<Pair<T, O>>;
}
impl<T: Send, O: Send> Receipt<T, O> for Mutex<Pair<T, O>> {
    fn state(&self) -> &Mutex<Pair<T, O>> {
        self
    }
}
fn empty<T, O>() -> Mutex<Pair<T, O>> {
    Mutex::new(Pair {
        worker: Some(None),
        result: Slot::Waiting(None),
    })
}
fn begin<T, O>(pair: &Mutex<Pair<T, O>>, cx: &Context<'_>) -> bool {
    let next = cx.waker().clone();
    let (poll, old) = arm(&mut pair.lock().unwrap().worker, next);
    drop(old);
    poll
}
fn resolve<T, O: Observer>(shared: &Mutex<Pair<T, O>>, value: Result<T, Cancelled>) {
    let mut pair = shared.lock().unwrap();
    let old = disarm(&mut pair.worker);
    let outcome = finish(&mut pair.result, value);
    drop(pair);
    drop(old);
    // Publish first. A faulty parent waker or abandoned output must
    // not unwind through the worker and strand unrelated submissions.
    match outcome {
        Ok(Some(waiter)) => {
            let _ = catch_unwind(AssertUnwindSafe(|| waiter.signal()));
        }
        Ok(None) => {}
        Err(value) => discard(value),
    }
}
#[cfg(target_has_atomic = "64")]
mod inline;
#[cfg(target_has_atomic = "64")]
pub(crate) use inline::Inline;

pub(super) fn pair<T: Send + 'static, O: Observer>() -> (Completion<T, O>, Handle<T, O>) {
    let shared = Arc::new(empty());
    (Completion(Some(shared.clone())), Handle(shared))
}

// This field must follow the payload and reservation in Submitted.
// Unwind, never-polled shutdown and cancellation all take this drop path.
pub(super) struct Completion<T, O: Observer>(Option<Shared<T, O>>);
impl<T, O: Observer> Completion<T, O> {
    pub(super) fn begin(&self, cx: &Context<'_>) -> bool {
        begin(self.0.as_ref().unwrap(), cx)
    }
    pub(super) fn resolve(&mut self, value: Result<T, Cancelled>) {
        let Some(shared) = self.0.take() else { return };
        resolve(&shared, value);
    }
}
impl<T, O: Observer> Drop for Completion<T, O> {
    fn drop(&mut self) {
        self.resolve(Err(Cancelled));
    }
}

/// A cross-thread join handle. Dropping it withdraws observation and requests cancellation.
#[must_use = "keep the handle until completion or the task will be cancelled"]
pub struct Handle<T, O>(Arc<dyn Receipt<T, O>>);

trait Cancel {
    fn request(&self);
}
impl<T, O> Cancel for Mutex<Pair<T, O>> {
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

impl<T, O> Handle<T, O> {
    // The set supplies a private callback factory. Already finished
    // children consume their result without allocating a callback.
    pub(super) fn poll_member(&mut self, make: impl FnOnce() -> O) -> Poll<Result<T, Cancelled>> {
        let mut pair = self.0.state().lock().unwrap();
        let observer = matches!(pair.result, Slot::Waiting(_)).then(make);
        let (previous, unused) = observe(&mut pair.result, observer);
        drop(pair);
        drop(unused);
        match previous {
            Slot::Waiting(_) => Poll::Pending,
            Slot::Finished(value) => Poll::Ready(value),
            Slot::Taken => unreachable!("one join consumer"),
        }
    }

    /// Splitting cancellation does not allocate or retain the payload.
    pub fn abort_handle(&self) -> AbortHandle
    where
        T: Send + 'static,
        O: 'static,
    {
        let weak = Arc::downgrade(&self.0);
        AbortHandle(weak)
    }
    /// Request cancellation on the owner. A running poll may still complete.
    pub fn abort(&self) {
        self.0.request();
    }
}

impl<T, O> Drop for Handle<T, O> {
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
impl<T> Future for Handle<T, Waker> {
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

// A TaskGroup keeps the handle when a borrowed wait is abandoned. Leave
// the worker armed and remove only the parent waker from the join slot.
struct Borrowed<'a, T> {
    child: &'a mut Handle<T, Waker>,
    armed: bool,
}
impl<T> Drop for Borrowed<'_, T> {
    fn drop(&mut self) {
        if self.armed {
            let observer =
                verus_async::join::unregister(&mut self.child.0.state().lock().unwrap().result);
            drop(observer);
        }
    }
}
impl<T> Handle<T, Waker> {
    pub(super) async fn wait(&mut self) -> Result<T, Cancelled> {
        let mut wait = Borrowed {
            child: self,
            armed: true,
        };
        let value = (&mut *wait.child).await;
        wait.armed = false;
        value
    }
}
