//! One computation with many observers.
use super::set::Member;
use crate::primitives::{retire_observer, wake_batch, wake_selected};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
};

enum State<F: Future> {
    Idle(Pin<Box<F>>),
    // One clone owns the future outside the lock.
    Polling,
    Done(Arc<F::Output>),
    Panicked,
}

/// Clones waiting for progress. At most one of them is responsible for
/// polling the future after it was woken.
#[derive(Default)]
struct Observers {
    next: u64,
    waiting: BTreeMap<u64, Waker>,
    // The future was woken since its last poll started, or was never polled.
    notified: bool,
    // The clone that polled last. It is the first choice for the next poll.
    driver: Option<u64>,
    // The clone whose waker was taken to deliver the notification. While
    // this is set, dropping that clone must pass the notification on.
    selected: Option<u64>,
}

impl Observers {
    fn select(&mut self) -> Option<Waker> {
        let id = match self.driver {
            Some(id) if self.waiting.contains_key(&id) => id,
            _ => *self.waiting.first_key_value()?.0,
        };
        self.selected = Some(id);
        self.waiting.remove(&id)
    }
}

/// The waker of the inner future. It is separate from the state so that it
/// stays sendable when the future is not.
struct Relay(Mutex<Observers>);

impl Relay {
    fn subscribe(&self) -> u64 {
        let mut observers = self.0.lock().unwrap();
        let id = observers.next;
        observers.next = id.checked_add(1).expect("observer identity exhausted");
        id
    }
    fn register(&self, id: u64, waker: Waker) -> Option<Waker> {
        self.0.lock().unwrap().waiting.insert(id, waker)
    }
    /// Register and take the notification in one step. A wake during the
    /// poll that follows therefore finds this clone waiting.
    fn drive(&self, id: u64, waker: Waker) -> (bool, Option<Waker>) {
        let mut observers = self.0.lock().unwrap();
        let old = observers.waiting.insert(id, waker);
        let notified = std::mem::take(&mut observers.notified);
        if notified {
            observers.driver = Some(id);
            observers.selected = None;
        }
        (notified, old)
    }
    /// Withdraw a clone. If it was responsible for a poll that has not
    /// started, another waiting clone becomes responsible.
    fn leave(&self, id: u64) {
        let (old, next) = {
            let mut observers = self.0.lock().unwrap();
            let old = observers.waiting.remove(&id);
            let owes = observers.notified && observers.selected == Some(id);
            let next = if owes {
                observers.selected = None;
                observers.select()
            } else {
                None
            };
            (old, next)
        };
        retire_observer(old);
        if let Some(next) = next {
            wake_selected(next);
        }
    }
    /// The future is finished. Every clone can make progress.
    fn wake_all(&self) {
        let batch = std::mem::take(&mut self.0.lock().unwrap().waiting);
        wake_batch(batch.into_values());
    }
}
impl Wake for Relay {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        let next = {
            let mut observers = self.0.lock().unwrap();
            if std::mem::replace(&mut observers.notified, true) {
                return; // The selected clone has not polled yet.
            }
            observers.select()
        };
        if let Some(next) = next {
            next.wake();
        }
    }
}

struct Core<F: Future> {
    state: Mutex<State<F>>,
    relay: Arc<Relay>,
}
impl<F: Future> Core<F> {
    fn publish(&self, state: State<F>) {
        let old = std::mem::replace(&mut *self.state.lock().unwrap(), state);
        debug_assert!(matches!(old, State::Polling));
    }
}

/// Exclusive ownership of the future during a poll. Unwinding drops the
/// future first and then poisons the shared state.
struct Attempt<'a, F: Future> {
    core: &'a Core<F>,
    future: Option<Pin<Box<F>>>,
    settled: bool,
}
impl<F: Future> Drop for Attempt<'_, F> {
    fn drop(&mut self) {
        if !self.settled {
            // A poll failure is already unwinding. Isolate the child
            // destructor before publishing the terminal state.
            drop(Member(self.future.take()));
            self.core.publish(State::Panicked);
            self.core.relay.wake_all();
        }
    }
}

/// A cloneable handle to one future. Create it with [shared].
///
/// Any clone can drive the future. A wake of the future wakes one waiting
/// clone, preferably the one that polled last. Completion wakes all of them.
/// Dropping a clone that was woken and did not poll yet wakes another one,
/// so dropping any clone leaves the others able to make progress. Dropping
/// the last clone drops the future. A completed clone can be polled again
/// and returns another copy of the output.
///
/// A woken clone that is kept without being polled or dropped delays the
/// others. This is the same rule as for any future that waits its turn in a
/// queue. Drop a clone when you stop waiting for it.
///
/// # Panics
/// If the future panics, the clone that polled it receives the original
/// panic. Every other poll, now or later, panics with a fixed message. The
/// future itself is dropped before other clones can observe this.
pub struct Shared<F: Future> {
    core: Arc<Core<F>>,
    id: u64,
}

/// Share one future among clones that each receive a copy of its output.
/// The future is only polled after it was woken, whichever clone is polled.
pub fn shared<F: Future>(future: F) -> Shared<F>
where
    F::Output: Clone,
{
    let relay = Arc::new(Relay(Mutex::new(Observers {
        notified: true,
        ..Observers::default()
    })));
    Shared {
        id: relay.subscribe(),
        core: Arc::new(Core {
            state: Mutex::new(State::Idle(Box::pin(future))),
            relay,
        }),
    }
}

impl<F: Future> Clone for Shared<F> {
    fn clone(&self) -> Self {
        Self {
            core: self.core.clone(),
            id: self.core.relay.subscribe(),
        }
    }
}
impl<F: Future> Drop for Shared<F> {
    fn drop(&mut self) {
        self.core.relay.leave(self.id);
    }
}
impl<F: Future> Unpin for Shared<F> {}

impl<F: Future> Shared<F>
where
    F::Output: Clone,
{
    /// Copy the output if it is ready. Never polls the future.
    pub fn peek(&self) -> Option<F::Output> {
        let output = match &*self.core.state.lock().unwrap() {
            State::Done(output) => output.clone(),
            _ => return None,
        };
        Some((*output).clone())
    }
}

impl<F: Future> Future for Shared<F>
where
    F::Output: Clone,
{
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let core = &*self.core;
        let waker = cx.waker().clone();
        // Registration happens under the state lock. The clone that finishes
        // a poll changes the state first and wakes afterwards, so it either
        // sees this registration or this clone sees the new state.
        let mut state = core.state.lock().unwrap();
        let (future, old) = match &*state {
            State::Done(output) => {
                let output = output.clone();
                drop(state);
                core.relay.leave(self.id);
                return Poll::Ready((*output).clone());
            }
            State::Panicked => {
                drop(state);
                core.relay.leave(self.id);
                panic!("a shared future panicked in another clone");
            }
            State::Polling => (None, core.relay.register(self.id, waker)),
            State::Idle(_) => {
                let (notified, old) = core.relay.drive(self.id, waker);
                let future = if notified {
                    match std::mem::replace(&mut *state, State::Polling) {
                        State::Idle(future) => Some(future),
                        _ => unreachable!(),
                    }
                } else {
                    None
                };
                (future, old)
            }
        };
        drop(state);
        let Some(future) = future else {
            retire_observer(old);
            return Poll::Pending;
        };
        let mut attempt = Attempt {
            core,
            future: Some(future),
            settled: false,
        };
        // User code. A panic here counts as one during the poll.
        retire_observer(old);
        let waker = Waker::from(core.relay.clone());
        let future = attempt.future.as_mut().unwrap().as_mut();
        match future.poll(&mut Context::from_waker(&waker)) {
            Poll::Pending => {
                core.publish(State::Idle(attempt.future.take().unwrap()));
                attempt.settled = true;
                // A wake during this poll selected this clone, which will
                // poll again or pass the notification on when dropped.
                Poll::Pending
            }
            Poll::Ready(output) => {
                // If the completed child panics in Drop, the output
                // is still unobserved. Preserve the destructor panic.
                let output = Member(Some(output));
                drop(attempt.future.take());
                let output = Arc::new(output.release());
                core.publish(State::Done(output.clone()));
                attempt.settled = true;
                core.relay.leave(self.id);
                core.relay.wake_all();
                Poll::Ready((*output).clone())
            }
        }
    }
}
