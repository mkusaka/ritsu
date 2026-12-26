//! One computation with many observers.
use super::set::Member;
use crate::primitives::{retire_observer, wake_batch};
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

struct Observers {
    // The inner future was woken since its last poll started.
    notified: bool,
    next: u64,
    waiting: BTreeMap<u64, Waker>,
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
    fn register(&self, id: u64, waker: &Waker) {
        let next = waker.clone();
        let old = self.0.lock().unwrap().waiting.insert(id, next);
        retire_observer(old);
    }
    fn unregister(&self, id: u64) {
        let old = self.0.lock().unwrap().waiting.remove(&id);
        retire_observer(old);
    }
    fn take_notified(&self) -> bool {
        std::mem::take(&mut self.0.lock().unwrap().notified)
    }
    fn is_notified(&self) -> bool {
        self.0.lock().unwrap().notified
    }
    /// Wake every waiting clone. Waking only one would lose the
    /// notification if its task never polls or drops that clone.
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
        self.0.lock().unwrap().notified = true;
        self.wake_all();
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
/// Any clone can drive the future. Dropping a clone, including the one that
/// polled last, leaves the others able to make progress. Dropping the last
/// clone drops the future. A completed clone can be polled again and returns
/// another copy of the output.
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
/// A wake of the future wakes all waiting clones.
pub fn shared<F: Future>(future: F) -> Shared<F>
where
    F::Output: Clone,
{
    let relay = Arc::new(Relay(Mutex::new(Observers {
        notified: true,
        next: 0,
        waiting: BTreeMap::new(),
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
        self.core.relay.unregister(self.id);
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
        // Register before reading the state. The clone that finishes a poll
        // changes the state before it wakes, so one side sees the other.
        core.relay.register(self.id, cx.waker());
        let mut state = core.state.lock().unwrap();
        let future = match &*state {
            State::Polling => return Poll::Pending,
            State::Done(output) => {
                let output = output.clone();
                drop(state);
                core.relay.unregister(self.id);
                return Poll::Ready((*output).clone());
            }
            State::Panicked => {
                drop(state);
                core.relay.unregister(self.id);
                panic!("a shared future panicked in another clone");
            }
            State::Idle(_) => {
                if !core.relay.take_notified() {
                    return Poll::Pending;
                }
                match std::mem::replace(&mut *state, State::Polling) {
                    State::Idle(future) => future,
                    _ => unreachable!(),
                }
            }
        };
        drop(state);
        let mut attempt = Attempt {
            core,
            future: Some(future),
            settled: false,
        };
        let waker = Waker::from(core.relay.clone());
        let future = attempt.future.as_mut().unwrap().as_mut();
        match future.poll(&mut Context::from_waker(&waker)) {
            Poll::Pending => {
                core.publish(State::Idle(attempt.future.take().unwrap()));
                attempt.settled = true;
                // A clone woken during this poll may have found it busy.
                if core.relay.is_notified() {
                    core.relay.wake_all();
                }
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
                core.relay.unregister(self.id);
                core.relay.wake_all();
                Poll::Ready((*output).clone())
            }
        }
    }
}
