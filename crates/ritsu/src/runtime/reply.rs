//! Shared control and join state. The observer can only reach the pair.
use super::*;
use verus_async::{
    join::{observe, Slot},
    receipt::{registration_plan, release_receipt, worker_plan},
    remote::{arm, disarm, resolve_pair, withdraw, withdraw_pair},
};

pub(super) trait Observer: Send + 'static {
    fn signal(self);
}
impl Observer for Waker {
    fn signal(self) {
        self.wake();
    }
}

type Outcome<T> = Result<T, JoinError>;
struct Pair<T, O> {
    worker: Option<Option<Waker>>,
    result: Slot<Outcome<T>, O>,
}
type Shared<T, O> = Arc<Mutex<Pair<T, O>>>;
trait Receipt<T, O>: Cancel + Send + Sync {
    fn state(&self) -> &Mutex<Pair<T, O>>;
    fn relayed(&self) -> bool {
        false
    }
}

// Only the observer holds a lasting strong reference to the relay.
// Its weak cancellation handles retain a fixed-size cell even if the
// original allocation contained a large future or output.
struct Relay<T, O>(Arc<dyn Receipt<T, O>>);
impl<T, O> Cancel for Relay<T, O> {
    fn request(&self) {
        self.0.request()
    }
}
impl<T, O> Receipt<T, O> for Relay<T, O> {
    fn state(&self) -> &Mutex<Pair<T, O>> {
        self.0.state()
    }
    fn relayed(&self) -> bool {
        true
    }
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
    let mut pair = pair.lock().unwrap();
    let same = matches!(&pair.worker, Some(Some(old)) if old.will_wake(cx.waker()));
    if let Some(run) = worker_plan(&pair.worker, same) {
        return run;
    }
    // Only the private owner polls this wrapper. Its waker is backed
    // by an internal Arc, so cloning cannot run a user callback.
    let (poll, old) = arm(&mut pair.worker, cx.waker().clone());
    drop(pair);
    drop(old);
    poll
}
fn resolve<T, O: Observer>(shared: &Mutex<Pair<T, O>>, value: Outcome<T>) {
    let mut pair = shared.lock().unwrap();
    let Pair { worker, result } = &mut *pair;
    let (old, outcome) = resolve_pair(worker, result, value);
    drop(pair);
    drop(old);
    // Publish first. A faulty parent waker or abandoned output must
    // not unwind through the worker and strand unrelated submissions.
    match outcome {
        Ok(Some(waiter)) => {
            let _ = isolated(|| waiter.signal());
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
    (Completion(Some(shared.clone())), Handle(Some(shared)))
}

// This field must follow the payload and reservation in Submitted.
// Unwind, never-polled shutdown and cancellation all take this drop path.
pub(super) struct Completion<T, O: Observer>(Option<Shared<T, O>>);
impl<T, O: Observer> Completion<T, O> {
    pub(super) fn begin(&self, cx: &Context<'_>) -> bool {
        begin(self.0.as_ref().unwrap(), cx)
    }
    pub(super) fn resolve(&mut self, value: Outcome<T>) {
        let Some(shared) = self.0.take() else { return };
        resolve(&shared, value);
    }
}
impl<T, O: Observer> Drop for Completion<T, O> {
    fn drop(&mut self) {
        self.resolve(Err(JoinError::cancelled()));
    }
}

/// A cross-thread join handle. Dropping it withdraws observation and requests cancellation.
#[must_use = "keep the handle until completion or the task will be cancelled"]
pub struct Handle<T, O>(Option<Arc<dyn Receipt<T, O>>>);

impl<T, O> std::fmt::Debug for Handle<T, O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTask")
            .field("consumed", &self.0.is_none())
            .finish_non_exhaustive()
    }
}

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
pub struct AbortHandle(Option<Weak<dyn Cancel + Send + Sync>>);
impl AbortHandle {
    #[cfg(all(test, target_has_atomic = "64"))]
    pub(super) fn storage_count(&self) -> usize {
        self.0.as_ref().unwrap().strong_count()
    }

    #[cfg(all(test, target_has_atomic = "64"))]
    pub(super) fn same_storage(&self, other: &Self) -> bool {
        Weak::ptr_eq(self.0.as_ref().unwrap(), other.0.as_ref().unwrap())
    }

    /// Request cancellation on the owner. This does nothing once the task has
    /// finished. A poll already in progress may still complete.
    pub fn abort(&self) {
        if let Some(shared) = self.0.as_ref().and_then(Weak::upgrade) {
            shared.request();
        }
    }
}

impl<T, O> Handle<T, O> {
    // The set supplies a private callback factory. Already finished
    // children consume their result without allocating a callback.
    pub(super) fn poll_member(&mut self, make: impl FnOnce() -> O) -> Poll<Outcome<T>> {
        let Some(handle) = self.0.as_ref() else {
            return Poll::Ready(Err(JoinError::cancelled()));
        };
        let mut pair = handle.state().lock().unwrap();
        let observer = matches!(pair.result, Slot::Waiting(_)).then(make);
        let (previous, unused) = observe(&mut pair.result, observer);
        drop(pair);
        drop(release_receipt(&mut self.0, &previous));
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
        let Some(handle) = self.0.as_ref() else {
            return AbortHandle(None);
        };
        let weak = Arc::downgrade(handle);
        AbortHandle(Some(weak))
    }
    /// Split a cancellation right backed by a small shared allocation.
    ///
    /// The first call on an unconsumed task allocates one relay. This and
    /// later splits may outlive the task without keeping its original
    /// allocation reserved. Previously issued direct handles are unchanged.
    pub fn compact_abort_handle(&mut self) -> AbortHandle
    where
        T: Send + 'static,
        O: 'static,
    {
        if self.0.as_ref().is_some_and(|handle| !handle.relayed()) {
            let original = self.0.take().unwrap();
            self.0 = Some(Arc::new(Relay(original)));
        }
        self.abort_handle()
    }

    /// Request cancellation on the owner. A running poll may still complete.
    pub fn abort(&self) {
        if let Some(handle) = self.0.as_ref() {
            handle.request();
        }
    }
}

type Withdrawal<T, O> = (Option<Waker>, Slot<Outcome<T>, O>);

impl<T, O> Handle<T, O> {
    // Keep the withdrawal cut separate from callbacks. A captured
    // signal may be delivered long after this slot has been reused.
    pub(super) fn take_withdrawal(&self) -> Option<Withdrawal<T, O>> {
        let mut pair = self.0.as_ref()?.state().lock().unwrap();
        let Pair { worker, result } = &mut *pair;
        Some(withdraw_pair(worker, result))
    }
}

// Takes the observer's place after detaching a task with compact abort
// handles. Those reach the task only through the relay, which this keeps
// alive until the result is published. The worker then runs this wake
// outside the result lock, and dropping it ends the cycle.
struct Detached<T>(Arc<dyn Receipt<T, Waker>>);
impl<T: Send + 'static> std::task::Wake for Detached<T> {
    fn wake(self: Arc<Self>) {
        let result = withdraw(&mut self.0.state().lock().unwrap().result);
        discard(result);
    }
}

impl<T: Send + 'static> Handle<T, Waker> {
    /// Keep the task running without observing its result.
    ///
    /// Its output or panic payload is dropped as soon as it finishes, and a
    /// panic in that destructor is contained. An existing [`AbortHandle`]
    /// can still cancel the task, and so does shutting down the runtime.
    pub fn detach(mut self) {
        // Leave the worker registration armed. Drop would request
        // cancellation, so take the receipt away from it.
        let Some(handle) = self.0.take() else { return };
        if handle.relayed() {
            let keep = Waker::from(Arc::new(Detached(handle.clone())));
            let (previous, unused) =
                observe(&mut handle.state().lock().unwrap().result, Some(keep));
            discard(previous);
            discard(unused);
        } else {
            let previous = withdraw(&mut handle.state().lock().unwrap().result);
            discard(previous);
        }
    }
}

impl<T, O> Drop for Handle<T, O> {
    fn drop(&mut self) {
        let Some((waiter, previous)) = self.take_withdrawal() else {
            return;
        };
        if let Some(waker) = waiter {
            waker.wake();
        }
        // An abandoned ready result may be one of many in a group.
        // Isolate each destructor so a second failure during cleanup
        // cannot abort the process or skip another child.
        discard(previous);
    }
}
impl<T> Future for Handle<T, Waker> {
    type Output = Outcome<T>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(handle) = self.0.as_ref() else {
            return Poll::Ready(Err(JoinError::cancelled()));
        };
        let state = handle.state();
        let mut pair = state.lock().unwrap();
        let same = matches!(&pair.result, Slot::Waiting(Some(old)) if old.will_wake(cx.waker()));
        let (keep, register) = registration_plan(&pair.result, same);
        if keep {
            return Poll::Pending;
        }
        let wake = if register {
            // Cloning a user waker may reenter the runtime. Recheck
            // the slot after cloning in case the worker finished.
            drop(pair);
            let wake = cx.waker().clone();
            pair = state.lock().unwrap();
            Some(wake)
        } else {
            None
        };
        let (previous, unused) = observe(&mut pair.result, wake);
        drop(pair);
        drop(release_receipt(&mut self.0, &previous));
        discard(unused);
        match previous {
            Slot::Waiting(observer) => {
                discard(observer);
                Poll::Pending
            }
            Slot::Finished(result) => Poll::Ready(result),
            Slot::Taken => Poll::Ready(Err(JoinError::cancelled())),
        }
    }
}

// A TaskGroup keeps the handle when a borrowed wait is abandoned. Leave
// the worker armed and remove only the parent waker from the join slot.
struct Borrowed<'a, T> {
    child: &'a mut Handle<T, Waker>,
}

impl<T> Drop for Borrowed<'_, T> {
    fn drop(&mut self) {
        if let Some(handle) = self.child.0.as_ref() {
            let observer =
                verus_async::join::unregister(&mut handle.state().lock().unwrap().result);
            discard(observer);
        }
    }
}
impl<T> Handle<T, Waker> {
    pub(super) async fn wait(&mut self) -> Outcome<T> {
        let wait = Borrowed { child: self };
        (&mut *wait.child).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_has_atomic = "64")]
    fn embedded(workers: usize, capacity: usize, limit: usize) -> io::Result<Runtime> {
        Runtime::builder()
            .workers(workers)
            .capacity(capacity)
            .work_stealing(true)
            .experimental_backend(ExperimentalBackend::Embedded)
            .max_embedded_size(limit)
            .build()
    }

    #[test]
    fn worker_reuses_then_replaces_and_retires_its_route() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Route(AtomicUsize);
        impl std::task::Wake for Route {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let (worker, handle) = pair::<(), Waker>();
        let old = Arc::new(Route(AtomicUsize::new(0)));
        let new = Arc::new(Route(AtomicUsize::new(0)));
        let old_wake = Waker::from(old.clone());
        let new_wake = Waker::from(new.clone());
        for _ in 0..3 {
            assert!(worker.begin(&Context::from_waker(&old_wake)));
            assert_eq!(Arc::strong_count(&old), 3);
        }
        assert!(worker.begin(&Context::from_waker(&new_wake)));
        assert_eq!(Arc::strong_count(&old), 2);
        handle.abort();
        assert!(!worker.begin(&Context::from_waker(&old_wake)));
        handle.abort();
        assert_eq!(old.0.load(Ordering::Relaxed), 0);
        assert_eq!(new.0.load(Ordering::Relaxed), 1);
        assert_eq!(Arc::strong_count(&new), 2);
    }

    #[test]
    fn consuming_a_result_retires_the_receipt_without_dropping_the_handle() {
        let (mut worker, mut handle) = pair::<_, Waker>();
        let before = handle.abort_handle();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Pin::new(&mut handle).poll(&mut cx).is_pending());
        worker.resolve(Ok(42));
        assert!(before.0.as_ref().unwrap().upgrade().is_some());
        assert_eq!(Pin::new(&mut handle).poll(&mut cx), Poll::Ready(Ok(42)));
        assert!(before.0.as_ref().unwrap().upgrade().is_none());
        before.abort();
        handle.abort();
        handle.abort_handle().abort();
        assert_eq!(
            Pin::new(&mut handle).poll(&mut cx),
            Poll::Ready(Err(JoinError::cancelled()))
        );
    }

    #[cfg(target_has_atomic = "64")]
    #[test]
    fn embedded_wakes_release_the_last_strong_reference_after_shutdown() {
        use std::{future::poll_fn, sync::mpsc, time::Duration};
        for action in 0..4 {
            let runtime = embedded(1, 1, usize::MAX).unwrap();
            let marker = Arc::new(());
            let guard = marker.clone();
            let (send, wait) = mpsc::channel();
            let mut once = Some(send);
            let task = runtime
                .spawn(poll_fn(move |cx| {
                    let _ = &guard;
                    let observer = cx.waker().clone();
                    once.take().unwrap().send(observer.clone()).unwrap();
                    if action == 0 {
                        Poll::Ready(observer)
                    } else {
                        Poll::Pending
                    }
                }))
                .unwrap();
            let weak = task.abort_handle();
            let wake = wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let ex = LocalExecutor::new();
            match action {
                0 => {
                    let observed = ex.run_until(task).unwrap();
                    assert!(wake.will_wake(&observed));
                    runtime.shutdown();
                }
                1 => {
                    weak.abort();
                    assert!(ex.run_until(task).is_err());
                    runtime.shutdown();
                }
                2 => {
                    drop(task);
                    runtime.shutdown();
                }
                _ => {
                    runtime.shutdown();
                    assert!(ex.run_until(task).is_err());
                }
            }
            assert_eq!(Arc::strong_count(&marker), 1);
            let storage = weak.0.as_ref().unwrap();
            assert_eq!(storage.strong_count(), 1);
            weak.abort();
            if action == 1 {
                // Keep the observer's successful upgrade live across the
                // last escaped wake. It now owns the final strong credit.
                let observer = storage.upgrade().unwrap();
                wake.wake();
                assert_eq!(storage.strong_count(), 1);
                observer.request();
                drop(observer);
            } else {
                wake.wake();
            }
            assert!(storage.upgrade().is_none());
        }
    }
    #[cfg(target_has_atomic = "64")]
    #[test]
    fn embedded_waker_clones_after_shutdown_race_the_last_weak_upgrade() {
        use std::future::poll_fn;

        for copies in [1, 2, 31] {
            let runtime = embedded(1, 1, usize::MAX).unwrap();
            let marker = Arc::new(());
            let guard = marker.clone();
            let task = runtime
                .spawn(poll_fn(move |cx| {
                    let _ = &guard;
                    Poll::Ready(cx.waker().clone())
                }))
                .unwrap();
            let weak = task.abort_handle();
            let wake = LocalExecutor::new().run_until(task).unwrap();
            runtime.shutdown();
            assert_eq!(Arc::strong_count(&marker), 1);
            let storage = weak.0.as_ref().unwrap();
            assert_eq!(storage.strong_count(), 1);
            let mut late = vec![wake.clone(); copies];
            assert_eq!(storage.strong_count(), copies + 1);
            wake.wake();
            let last = late.pop().unwrap();
            for stale in late {
                stale.wake();
            }
            assert_eq!(storage.strong_count(), 1);
            thread::scope(|scope| {
                scope.spawn(move || last.wake());
                if let Some(observer) = storage.upgrade() {
                    observer.request();
                }
            });
            weak.abort();
            assert!(storage.upgrade().is_none());
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    }

    #[cfg(target_has_atomic = "64")]
    #[test]
    fn bounded_wakes_choose_per_payload_and_result_after_stealing() {
        use std::{future::poll_fn, sync::mpsc, time::Duration};
        for limit in [0, 512, usize::MAX] {
            let rt = embedded(2, 4, limit).unwrap();
            let spawner = rt.spawner();
            let ex = LocalExecutor::new();
            let (send, ready) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let held = spawner
                .spawn_on(0, async move {
                    send.send(thread::current().id()).unwrap();
                    gate.recv_timeout(Duration::from_secs(5)).unwrap();
                })
                .unwrap();
            let source = ready.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut stale = Vec::new();
            let mut weak = Vec::new();
            for _ in 0..2 {
                let task = spawner
                    .spawn_preferred(
                        0,
                        poll_fn(|cx| Poll::Ready((thread::current().id(), cx.waker().clone()))),
                    )
                    .unwrap();
                weak.push(task.abort_handle());
                let (owner, waker) = ex.run_until(task).unwrap();
                assert_ne!(owner, source);
                stale.push(waker);
                let payload = [7u8; 4096];
                let task = spawner
                    .spawn_preferred(
                        0,
                        poll_fn(move |cx| {
                            std::hint::black_box(&payload);
                            Poll::Ready(cx.waker().clone())
                        }),
                    )
                    .unwrap();
                weak.push(task.abort_handle());
                stale.push(ex.run_until(task).unwrap());
                let task = spawner
                    .spawn_preferred(
                        0,
                        poll_fn(|cx| Poll::Ready(([8u8; 4096], cx.waker().clone()))),
                    )
                    .unwrap();
                weak.push(task.abort_handle());
                stale.push(ex.run_until(task).unwrap().1);
            }
            release.send(()).unwrap();
            ex.run_until(held).unwrap();
            rt.shutdown();
            for (i, (waker, abort)) in stale.into_iter().zip(weak).enumerate() {
                let storage = abort.0.as_ref().unwrap();
                let retained = limit == usize::MAX || (limit == 512 && i % 3 == 0);
                assert_eq!(storage.strong_count(), usize::from(retained));
                abort.abort();
                waker.wake();
                assert!(storage.upgrade().is_none());
            }
        }
    }
}
