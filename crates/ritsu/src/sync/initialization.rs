use super::{CancellationToken, Mutex, MutexGuard};
use crate::primitives::{wake_batch, Ticket, Tickets};
use std::{
    convert::Infallible,
    future::Future,
    sync::{Mutex as Cell, OnceLock as Storage},
    task::Poll,
};

include!("init_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $($i)* };
}
init_steps!(run);

struct Signals {
    turn: Mutex<()>,
    published: Cell<Option<CancellationToken>>,
}

/// A shared, asynchronously initialized cell. An error or cancellation
/// gives the next caller a turn. Recursively initializing the same cell
/// from an initializer will deadlock.
pub struct OnceCell<T> {
    value: Storage<T>,
    signals: Storage<Signals>,
}

/// The synchronized OnceCell under its lock-oriented spelling.
/// Initialization and waiting are asynchronous under either name.
pub type OnceLock<T> = OnceCell<T>;

impl<T> Default for OnceCell<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> OnceCell<T> {
    pub const fn new() -> Self {
        Self {
            value: Storage::new(),
            signals: Storage::new(),
        }
    }
    pub fn get(&self) -> Option<&T> {
        self.value.get()
    }
    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.value.get_mut()
    }
    pub fn into_inner(self) -> Option<T> {
        self.value.into_inner()
    }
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
        let observer = self.signals().published.lock().unwrap().take();
        if let Some(observer) = observer {
            observer.cancel();
        }
        drop(turn);
        self.get().unwrap()
    }
    /// Wait for publication without becoming an initializer.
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
            token.get_or_insert_with(CancellationToken::new).clone()
        };
        observer.cancelled().await;
        self.get().unwrap()
    }
    /// Return the original value if another caller published first.
    pub async fn set(&self, value: T) -> Result<(), T> {
        match self.turn().await {
            Ok(turn) => {
                self.publish(value, turn);
                Ok(())
            }
            Err(_) => Err(value),
        }
    }
    pub async fn get_or_init<F, Fut>(&self, init: F) -> &T
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        if let Some(value) = self.get() {
            return value;
        }
        match self
            .get_or_try_init(|| async { Ok::<T, Infallible>(init().await) })
            .await
        {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }
    pub async fn get_or_try_init<F, Fut, E>(&self, init: F) -> Result<&T, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let permit = match self.turn().await {
            Ok(turn) => turn,
            Err(value) => return Ok(value),
        };
        Ok(self.publish(init().await?, permit))
    }
}

#[derive(Default)]
struct Queue {
    waits: Tickets,
    broadcast_end: Ticket,
}

/// Condition variable for the asynchronous Mutex. Notifications are
/// unbuffered. Always check the predicate while holding its mutex.
#[derive(Default)]
pub struct Condvar(Cell<Queue>);
impl Condvar {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register before releasing the guard and reacquire its mutex
    /// before returning. Cancellation while reacquiring forwards a
    /// selected single notification to the next waiter if possible.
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
            drop(retired);
            if ready {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        let result = lock.lock().await;
        wake.ticket = None;
        result
    }

    pub async fn wait_while<'a, T>(
        &self,
        mut guard: MutexGuard<'a, T>,
        mut predicate: impl FnMut(&mut T) -> bool,
    ) -> MutexGuard<'a, T> {
        while predicate(&mut *guard) {
            guard = self.wait(guard).await;
        }
        guard
    }

    pub fn notify_one(&self) -> bool {
        let next = self.0.lock().unwrap().waits.select();
        if let Some((_, observer)) = next {
            if let Some(observer) = observer {
                crate::primitives::wake_selected(observer);
            }
            true
        } else {
            false
        }
    }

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
        let wake = if redirect(selected, id, state.broadcast_end) {
            state.waits.select()
        } else {
            None
        };
        drop(state);
        crate::primitives::retire_observer(old.flatten());
        if let Some((_, Some(wake))) = wake {
            crate::primitives::wake_selected(wake);
        }
    }
}
