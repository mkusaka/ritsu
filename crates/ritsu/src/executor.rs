//! A local FIFO executor. Only scheduling metadata crosses threads.

use crate::state::{step, Effect, Event, State};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::task::{Context, Poll, Wake, Waker};

#[derive(Default)]
struct Ready {
    tasks: VecDeque<Arc<Signal>>,
    root: bool,
    parked: bool,
}

#[derive(Default)]
struct Queue {
    ready: Mutex<Ready>,
    available: Condvar,
}

impl Queue {
    fn enqueue(&self, signal: Arc<Signal>) {
        self.publish(|ready| ready.tasks.push_back(signal));
    }

    // Only the owner can wait. Test the flag under the same lock used by
    // Condvar::wait so we cannot miss a concurrent transition to sleep.
    fn publish(&self, update: impl FnOnce(&mut Ready)) {
        let mut ready = self.ready.lock().unwrap();
        update(&mut ready);
        let parked = ready.parked;
        drop(ready);
        if parked {
            self.available.notify_one();
        }
    }

    fn wait(&self) -> bool {
        let mut ready = self.ready.lock().unwrap();
        while !ready.root && ready.tasks.is_empty() {
            ready.parked = true;
            ready = self.available.wait(ready).unwrap();
            ready.parked = false;
        }
        std::mem::take(&mut ready.root)
    }
}

impl Wake for Queue {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.publish(|ready| ready.root = true);
    }
}

struct Signal {
    id: usize,
    state: Mutex<State>,
    queue: Weak<Queue>,
}

impl Signal {
    fn apply(self: &Arc<Self>, event: Event) -> Effect {
        let mut state = self.state.lock().unwrap();
        let previous = *state;
        let (next, effect) = step(previous, event);
        *state = next;
        // A queued cancellation already has a queue entry. An idle cancellation
        // needs one so the owner thread can destroy the non-Send future.
        if effect == Effect::Enqueue || (previous == State::Idle && effect == Effect::Drop) {
            if let Some(queue) = self.queue.upgrade() {
                queue.enqueue(self.clone());
            }
        }
        effect
    }
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.apply(Event::Wake);
    }
}

struct Job {
    signal: Arc<Signal>,
    future: Pin<Box<dyn Future<Output = ()>>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        // Retire the signal before user destructors run, including on unwind.
        let mut state = self.signal.state.lock().unwrap();
        *state = step(step(*state, Event::Cancel).0, Event::Pending).0;
    }
}

/// The executor discarded the task before it produced a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

enum Join<T> {
    Waiting(Option<Waker>),
    Finished(Result<T, Cancelled>),
    Taken,
}

struct Sender<T>(Rc<RefCell<Join<T>>>);

impl<T> Sender<T> {
    fn finish(&self, result: Result<T, Cancelled>) {
        let previous = {
            let mut slot = self.0.borrow_mut();
            if !matches!(*slot, Join::Waiting(_)) {
                return;
            }
            std::mem::replace(&mut *slot, Join::Finished(result))
        };
        if let Join::Waiting(Some(waker)) = previous {
            waker.wake();
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.finish(Err(Cancelled));
    }
}

/// A local join handle. Dropping it requests cancellation unless detached.
#[must_use = "await or detach the task, otherwise it is cancelled"]
pub struct Task<T> {
    join: Rc<RefCell<Join<T>>>,
    signal: Arc<Signal>,
    attached: bool,
}

impl<T> Task<T> {
    /// Request cancellation. A poll already in progress may still finish.
    pub fn abort(&self) {
        self.signal.apply(Event::Cancel);
    }

    /// Keep the task running without observing its result.
    pub fn detach(mut self) {
        self.attached = false;
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        if self.attached {
            self.abort();
        }
    }
}

impl<T> Future for Task<T> {
    type Output = Result<T, Cancelled>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let replacement = Join::Waiting(Some(cx.waker().clone()));
        let mut slot = self.join.borrow_mut();
        match std::mem::replace(&mut *slot, replacement) {
            Join::Waiting(old) => {
                drop(slot);
                drop(old);
                Poll::Pending
            }
            Join::Finished(result) => {
                let old = std::mem::replace(&mut *slot, Join::Taken);
                drop(slot);
                drop(old);
                Poll::Ready(result)
            }
            Join::Taken => panic!("polled a completed task"),
        }
    }
}

#[derive(Default)]
struct Registry {
    slots: Vec<Option<Job>>,
    free: Vec<usize>,
}

// Keep the slot reserved across a reentrant spawn or tick. Return it on unwind.
struct Lease<'a> {
    registry: &'a RefCell<Registry>,
    index: usize,
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut registry = self.registry.borrow_mut();
        if registry.slots[self.index].is_none() {
            registry.free.push(self.index);
        }
    }
}

/// A single-owner executor accepting wakeups from any thread.
#[derive(Default)]
pub struct LocalExecutor {
    queue: Arc<Queue>,
    jobs: RefCell<Registry>,
    driving: Cell<bool>,
}

impl LocalExecutor {
    /// Create an empty executor on the current thread.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a future without polling it. Each task has a unique signal even when storage is reused.
    pub fn spawn_local<T: 'static>(&self, future: impl Future<Output = T> + 'static) -> Task<T> {
        let mut registry = self.jobs.borrow_mut();
        let id = registry.free.pop().unwrap_or_else(|| {
            registry.slots.push(None);
            registry.slots.len() - 1
        });
        let signal = Arc::new(Signal {
            id,
            state: Mutex::new(State::Queued),
            queue: Arc::downgrade(&self.queue),
        });
        let join = Rc::new(RefCell::new(Join::Waiting(None)));
        let sender = Sender(join.clone());
        let job = Job {
            signal: signal.clone(),
            future: Box::pin(async move {
                let value = future.await;
                sender.finish(Ok(value));
            }),
        };
        registry.slots[id] = Some(job);
        drop(registry);
        self.queue.enqueue(signal.clone());
        Task {
            join,
            signal,
            attached: true,
        }
    }

    /// Process one queued task or cancellation. Return false when idle.
    pub fn tick(&self) -> bool {
        // Never hold the queue lock or registry borrow across a poll or drop.
        let next = self.queue.ready.lock().unwrap().tasks.pop_front();
        let Some(signal) = next else {
            return false;
        };
        let mut job = {
            let mut registry = self.jobs.borrow_mut();
            let slot = &mut registry.slots[signal.id];
            if !slot
                .as_ref()
                .is_some_and(|job| Arc::ptr_eq(&job.signal, &signal))
            {
                return true;
            }
            slot.take().unwrap()
        };
        let _lease = Lease {
            registry: &self.jobs,
            index: signal.id,
        };
        if signal.apply(Event::Begin) == Effect::Poll {
            let waker = Waker::from(signal.clone());
            let mut cx = Context::from_waker(&waker);
            match job.future.as_mut().poll(&mut cx) {
                Poll::Ready(()) => {
                    signal.apply(Event::Ready);
                }
                Poll::Pending => {
                    if signal.apply(Event::Pending) != Effect::Drop {
                        self.jobs.borrow_mut().slots[signal.id] = Some(job);
                    }
                }
            }
        }
        true
    }

    /// Drive local tasks until the root future finishes. Task panics propagate.
    ///
    /// # Panics
    /// Panics if called recursively on the same executor.
    pub fn run_until<F: Future>(&self, future: F) -> F::Output {
        assert!(!self.driving.replace(true), "nested run_until");
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _reset = Reset(&self.driving);
        let waker = Waker::from(self.queue.clone());
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        self.queue.wake_by_ref();
        loop {
            if self.queue.wait() {
                if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                    return value;
                }
            }
            self.tick();
        }
    }
}
