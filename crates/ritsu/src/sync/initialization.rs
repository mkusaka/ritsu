use super::{CancellationToken, Mutex, MutexGuard};
use crate::channel::SendInput;
use crate::primitives::{wake_batch, Ticket, Tickets};
use crate::sys::sync::Mutex as Cell;
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::OnceLock as Storage,
    task::{Context, Poll},
};

#[path = "completion_steps.rs"]
mod completion_steps;
#[path = "init_steps.rs"]
mod init_steps;
use init_steps::*;

// Only the initializer owns its work. Cancellation drops it in place,
// including for a future that cannot be moved after its first poll.
pin_project_lite::pin_project! {
    struct Running<F> {
        #[pin]
        work: Option<F>,
    }

    impl<F> PinnedDrop for Running<F> {
        fn drop(this: Pin<&mut Self>) {
            if std::mem::needs_drop::<F>() && std::thread::panicking() {
                // Replace the pinned slot while catching a secondary panic.
                let _ = crate::blocking::isolated(|| this.project().work.set(None));
            }
        }
    }
}

impl<F: Future> Future for Running<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut work = self.project().work;
        let result = work.as_mut().as_pin_mut().unwrap().poll(cx);
        if !std::mem::needs_drop::<F>() {
            return result;
        }
        let Poll::Ready(value) = result else {
            return Poll::Pending;
        };
        // The completed future can still panic when dropped. Hold its
        // result behind the same unwind guard until that drop succeeds.
        Poll::Ready(completion_steps::retire_ready(value, || work.set(None)))
    }
}

struct Signals {
    turn: Mutex<()>,
    published: Cell<Option<CancellationToken>>,
}

/// A cell initialized at most once by an asynchronous function.
///
/// Concurrent callers wait for the running initializer. If it fails, panics or
/// is cancelled, the next caller runs its own. Initializing the same cell from
/// within its initializer deadlocks.
///
/// If the call that initializes is only kept, neither polled nor dropped, all others wait
/// for it. Drop a pending call, instead of keeping it across other work.
///
/// ```
/// use ritsu::{sync::OnceCell, LocalExecutor};
///
/// let cell = OnceCell::new();
/// LocalExecutor::new().run_until(async {
///     assert_eq!(cell.get_or_try_init(|| async { Err::<u8, _>("no") }).await, Err("no"));
///     assert_eq!(*cell.get_or_init(|| async { 1 }).await, 1);
///     assert_eq!(*cell.get_or_init(|| async { 2 }).await, 1);
/// });
/// ```
pub struct OnceCell<T> {
    value: Storage<T>,
    signals: Storage<Signals>,
}

impl<T> Default for OnceCell<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> OnceCell<T> {
    /// Create an empty cell. Usable in a static.
    pub const fn new() -> Self {
        Self {
            value: Storage::new(),
            signals: Storage::new(),
        }
    }
    /// The value, or None if it is not initialized yet.
    pub fn get(&self) -> Option<&T> {
        self.value.get()
    }
    /// The value for modification, or None if it is not initialized.
    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.value.get_mut()
    }
    /// Consume the cell and return the value, if any.
    pub fn into_inner(self) -> Option<T> {
        self.value.into_inner()
    }
    /// Remove the value and leave the cell empty for another initialization.
    pub fn take(&mut self) -> Option<T> {
        self.signals.take();
        self.value.take()
    }
    fn signals(&self) -> &Signals {
        self.signals.get_or_init(|| Signals {
            turn: Mutex::new(()),
            published: Cell::new(None),
        })
    }
    async fn turn(&self) -> Result<MutexGuard<'_, ()>, &T> {
        let mut permit = None;
        loop {
            let value = self.get();
            match init_step(value.is_some(), permit.is_some()) {
                Init::Read => return Err(value.unwrap()),
                Init::Acquire => permit = Some(self.signals().turn.lock().await),
                Init::Run => return Ok(permit.unwrap()),
            }
        }
    }
    fn publish(&self, value: T, turn: MutexGuard<'_, ()>) -> &T {
        assert!(self.value.set(value).is_ok(), "duplicate initialization");
        let observer = publish_observers(&mut self.signals().published.lock().unwrap());
        if let Some(observer) = observer {
            observer.cancel();
        }
        drop(turn);
        self.get().unwrap()
    }
    /// Wait for another caller to initialize the cell. Never completes if nobody
    /// does.
    pub async fn wait(&self) -> &T {
        if let Some(value) = self.get() {
            return value;
        }
        // Serialize the second check with detaching the observer set.
        // The first waiting observer pays for the shared token.
        let observer = {
            let mut token = self.signals().published.lock().unwrap();
            if let Some(value) = self.get() {
                return value;
            }
            if token.is_none() {
                install_observer(&mut token, CancellationToken::new());
            }
            token.as_ref().unwrap().clone()
        };
        observer.cancelled().await;
        self.get().unwrap()
    }
    /// Initialize the cell with this value. Returns it if the cell already has
    /// one.
    ///
    /// If an initializer is running, this waits for it and stores the value only
    /// if that initializer does not succeed. Dropping a pending call discards the
    /// value.
    pub fn set(&self, value: T) -> impl Future<Output = Result<(), T>> + '_ {
        // Protect the input even if the call is cancelled before its first poll.
        let mut input = crate::channel::SendInput(Some(value));
        async move {
            match self.turn().await {
                Ok(turn) => {
                    self.publish(input.take(), turn);
                    Ok(())
                }
                Err(_) => Err(input.take()),
            }
        }
    }
    /// Return the value, running `init` if the cell is empty and no other
    /// initializer succeeds first. Dropping the future while it runs `init` drops
    /// that work and gives the next caller a turn.
    #[inline]
    pub fn get_or_init<F, Fut>(&self, init: F) -> impl Future<Output = &T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        let input = crate::channel::SendInput(Some(init));
        async move {
            if let Some(value) = self.get() {
                return value;
            }
            self.initialize(input).await
        }
    }
    // Keep the already-initialized probe separate from the suspended path.
    #[inline(never)]
    async fn initialize<F, Fut>(&self, mut init: crate::channel::SendInput<F>) -> &T
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        let permit = self.signals().turn.lock().await;
        let existing = self.get();
        if let Init::Read = init_step(existing.is_some(), true) {
            return existing.unwrap();
        }
        let work = start_work(init.take());
        self.publish(Running { work }.await, permit)
    }
    /// Like [`OnceCell::get_or_init`] with a fallible initializer. An error is
    /// returned only to its own caller and leaves the cell empty.
    pub fn get_or_try_init<F, Fut, E>(&self, init: F) -> impl Future<Output = Result<&T, E>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let mut init = crate::channel::SendInput(Some(init));
        async move {
            let permit = match self.turn().await {
                Ok(turn) => turn,
                Err(value) => return Ok(value),
            };
            let work = start_work(init.take());
            Ok(self.publish(Running { work }.await?, permit))
        }
    }
}

#[derive(Default)]
struct Queue {
    waits: Tickets,
    broadcast_end: Ticket,
    // Selected by notify_one and still able to pass the notification on. A
    // later broadcast detaches only waiting tickets, so it leaves these alone.
    single: BTreeMap<Ticket, ()>,
}

/// A condition variable for the asynchronous [`Mutex`].
///
/// Notifications are not stored. Always check the condition while holding the
/// mutex, or use [`Condvar::wait_while`].
///
/// ```
/// use ritsu::{future, sync::{Condvar, Mutex}, LocalExecutor};
///
/// let ready = Mutex::new(false);
/// let changed = Condvar::new();
/// LocalExecutor::new().run_until(future::join(
///     async {
///         let guard = ready.lock().await;
///         let guard = changed.wait_while(guard, |ready| !*ready).await;
///         assert!(*guard);
///     },
///     async {
///         *ready.lock().await = true;
///         changed.notify_one();
///     },
/// ));
/// ```
#[derive(Default)]
pub struct Condvar(Cell<Queue>);
impl Condvar {
    /// Create a condition variable without waiters.
    pub fn new() -> Self {
        Self::default()
    }

    /// Release the mutex, wait for a notification and lock the mutex again.
    ///
    /// The first poll registers before releasing the mutex, so a notification sent
    /// after the release is not missed. Dropping the future leaves the mutex
    /// released. If it was selected by [`Condvar::notify_one`], the notification
    /// passes to the next waiter if there is one.
    pub async fn wait<'a, T>(&self, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
        let lock = guard.source();
        let ticket = self.0.lock().unwrap().waits.insert(None);
        let mut wake = WakeRight {
            condition: self,
            ticket: Some(ticket),
        };
        drop(guard);
        std::future::poll_fn(|cx| {
            let observer = cx.waker().clone();
            // Keep the cancellation right until reacquisition succeeds.
            let mut registration = wake.ticket;
            let (ready, retired) =
                self.0
                    .lock()
                    .unwrap()
                    .waits
                    .poll_retry(&mut registration, Some(observer), true);
            crate::primitives::retire_observer(retired.flatten());
            if ready {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        let result = lock.lock().await;
        wake.ticket = None;
        finish_single(&mut self.0.lock().unwrap().single, ticket, 0);
        result
    }

    /// Wait until the predicate returns false. It runs with the mutex held, first
    /// before any waiting and then after each notification.
    pub fn wait_while<'a: 'wait, 'wait, T>(
        &'wait self,
        mut guard: MutexGuard<'a, T>,
        predicate: impl FnMut(&mut T) -> bool + 'wait,
    ) -> impl Future<Output = MutexGuard<'a, T>> + 'wait {
        let mut predicate = crate::channel::SendInput(Some(predicate));
        async move {
            while predicate.0.as_mut().unwrap()(&mut *guard) {
                guard = self.wait(guard).await;
            }
            guard
        }
    }

    /// Wake the oldest waiter. Returns false if there was none.
    pub fn notify_one(&self) -> bool {
        let mut state = self.0.lock().unwrap();
        let next = state.waits.select();
        grant_single(&mut state.single, &next);
        drop(state);
        if let Some((_, observer)) = next {
            if let Some(observer) = observer {
                crate::primitives::wake_selected(observer);
            }
            true
        } else {
            false
        }
    }

    /// Wake every current waiter and return their count.
    pub fn notify_all(&self) -> usize {
        let mut state = self.0.lock().unwrap();
        state.broadcast_end = state.waits.watermark();
        let batch = state.waits.batch();
        drop(state);
        let count = batch.len();
        wake_batch(batch.into_values().flatten());
        count
    }
}

struct WakeRight<'a> {
    condition: &'a Condvar,
    ticket: Option<Ticket>,
}
impl Drop for WakeRight<'_> {
    fn drop(&mut self) {
        let Some(id) = self.ticket else { return };
        let mut state = self.condition.0.lock().unwrap();
        let (old, selected) = state.waits.abandon(&mut self.ticket);
        // No broadcast covers a ticket that notify_one selected.
        let end = state.broadcast_end;
        let end = finish_single(&mut state.single, id, end);
        let wake = if redirect(selected, id, end) {
            state.waits.select()
        } else {
            None
        };
        grant_single(&mut state.single, &wake);
        drop(state);
        crate::primitives::retire_observer(old.flatten());
        if let Some((_, Some(wake))) = wake {
            crate::primitives::wake_selected(wake);
        }
    }
}
