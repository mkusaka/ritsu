//! Owner-local pinned task storage. Only notification metadata crosses threads.
use crate::executor::after_release;
use crate::{
    state::{apply, Effect, Event, State},
    Cancelled,
};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::{Arc, Condvar, Mutex, Weak},
    task::{Context, Poll, Wake, Waker},
};

include!("compact_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
compact_steps!(rust_items);
include!("compact_result.rs");
compact_result!(rust_items);

pin_project_lite::pin_project! {
    struct Storage<F: Future> {
        #[pin]
        future: Option<F>,
        output: Option<F::Output>,
    }
}

trait Runnable {
    fn run(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()>;
    fn take(self: Pin<&mut Self>, destination: &mut dyn Any);
}

impl<F: Future + 'static> Runnable for Storage<F> {
    fn run(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut this = self.project();
        let output = std::task::ready!(this.future.as_mut().as_pin_mut().unwrap().poll(cx));
        this.future.set(None);
        publish(this.output, output);
        Poll::Ready(())
    }

    fn take(self: Pin<&mut Self>, destination: &mut dyn Any) {
        let target = destination.downcast_mut::<Option<F::Output>>().unwrap();
        extract(self.project().output, target);
    }
}

type Job = Pin<Box<dyn Runnable>>;

#[derive(Default)]
struct Ready {
    queue: VecDeque<usize>,
    root: bool,
    parked: bool,
}
#[derive(Default)]
struct Schedule {
    ready: Mutex<Ready>,
    available: Condvar,
}
impl Schedule {
    fn update(&self, update: impl FnOnce(&mut Ready)) -> bool {
        let mut ready = self.ready.lock().unwrap();
        update(&mut ready);
        ready.parked
    }

    fn publish(&self, update: impl FnOnce(&mut Ready)) {
        if self.update(update) {
            self.available.notify_one();
        }
    }
}
impl Wake for Schedule {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.publish(|q| q.root = true);
    }
}

// One reusable signal for sequential polls. A pending task retains its
// signal. An escaped waker prevents repurposing even after retirement.
struct Signal {
    owner: Weak<Schedule>,
    index: usize,
    state: Mutex<State>,
}
impl Signal {
    fn new(owner: &Arc<Schedule>, index: usize) -> Arc<Self> {
        Arc::new(Self {
            owner: Arc::downgrade(owner),
            index,
            state: Mutex::new(State::Running),
        })
    }
    // The polling owner already holds the scheduler alive. A wake from
    // another thread still takes the weak path below.
    fn local_event(&self, event: Event, schedule: &Schedule) -> Effect {
        let mut state = self.state.lock().unwrap();
        let (next, effect, enqueue) = apply(*state, event);
        *state = next;
        if enqueue {
            schedule.ready.lock().unwrap().queue.push_back(self.index);
        }
        effect
    }
    fn event(&self, event: Event) -> Effect {
        let (effect, notify) = self.transition(event);
        if let Some(owner) = notify {
            owner.available.notify_one();
        }
        effect
    }

    // Keep insertion under the signal lock. Return the notification
    // obligation so the signal lock is free before notify_one.
    fn transition(&self, event: Event) -> (Effect, Option<Arc<Schedule>>) {
        let mut state = self.state.lock().unwrap();
        let (next, effect, enqueue) = apply(*state, event);
        *state = next;
        if enqueue {
            if let Some(owner) = self.owner.upgrade() {
                if owner.update(|q| q.queue.push_back(self.index)) {
                    return (effect, after_release(state, Some(owner)));
                }
            }
        }
        (effect, None)
    }
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        let (_, notify) = self.transition(Event::Wake);
        // Release this owned waker before notifying a sleeping owner.
        let notify = after_release(self, notify);
        if let Some(owner) = notify {
            owner.available.notify_one();
        }
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.event(Event::Wake);
    }
}

enum Phase {
    Vacant(Option<usize>),
    Queued,
    Pending(Arc<Signal>),
    Polling,
    Done,
}
struct Slot {
    generation: u64,
    phase: Phase,
    body: Option<Job>,
    observer: Option<Waker>,
    attached: bool,
    cancelled: bool,
}
#[derive(Default)]
struct Registry {
    jobs: Vec<Slot>,
    free: Option<usize>,
    generation: u64,
    spare: Option<Arc<Signal>>,
}
impl Registry {
    fn release(&mut self, index: usize) -> Slot {
        let next = self.free.replace(index);
        std::mem::replace(
            &mut self.jobs[index],
            Slot {
                generation: 0,
                phase: Phase::Vacant(next),
                body: None,
                observer: None,
                attached: false,
                cancelled: false,
            },
        )
    }
    fn signal(&mut self, schedule: &Arc<Schedule>, index: usize) -> Arc<Signal> {
        if let Some(mut spare) = self.spare.take() {
            if let Some(unique) = Arc::get_mut(&mut spare) {
                unique.index = index;
                *unique.state.get_mut().unwrap() = State::Running;
                return spare;
            }
        }
        Signal::new(schedule, index)
    }
}

/// A local join handle. Dropping it requests cancellation unless detached.
#[must_use]
pub struct Task<T> {
    registry: Rc<RefCell<Registry>>,
    index: usize,
    generation: u64,
    marker: std::marker::PhantomData<fn() -> T>,
}
impl<T> Task<T> {
    /// Request cancellation. A poll already in progress may still finish.
    pub fn abort(&self) {
        let mut registry = self.registry.borrow_mut();
        let slot = &mut registry.jobs[self.index];
        if can_abort(self.generation, Some(slot.generation)) && !slot.cancelled {
            slot.cancelled = true;
            if let Phase::Pending(signal) = &slot.phase {
                signal.event(Event::Cancel);
            }
        }
    }
    /// Keep the task running without observing its result.
    pub fn detach(mut self) {
        self.unregister();
    }
    fn unregister(&mut self) {
        let mut registry = self.registry.borrow_mut();
        let slot = &mut registry.jobs[self.index];
        if self.generation == 0 || self.generation != slot.generation {
            return;
        }
        self.generation = 0;
        slot.attached = false;
        let observer = slot.observer.take();
        let finished = matches!(slot.phase, Phase::Done).then(|| registry.release(self.index));
        drop(registry);
        drop(observer);
        drop(finished);
    }
}
impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        if self.generation != 0 {
            self.abort();
            self.unregister();
        }
    }
}
impl<T: 'static> Future for Task<T> {
    type Output = Result<T, Cancelled>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let next = cx.waker().clone();
        let mut registry = this.registry.borrow_mut();
        let slot = &mut registry.jobs[this.index];
        if this.generation == 0 || slot.generation != this.generation {
            return Poll::Ready(Err(Cancelled));
        }
        if !matches!(slot.phase, Phase::Done) {
            let old = slot.observer.replace(next);
            drop(registry);
            drop(old);
            return Poll::Pending;
        }
        let mut job = registry.release(this.index).body.unwrap();
        this.generation = 0;
        drop(registry);
        let mut out = None::<T>;
        job.as_mut().take(&mut out);
        Poll::Ready(Ok(out.unwrap()))
    }
}

// Runs on cancellation and unwinding too. No callback or user destructor
// executes under a registry borrow. The poller owns the only body.
struct Lease<'a> {
    schedule: &'a Schedule,
    registry: &'a RefCell<Registry>,
    index: usize,
    signal: Option<Arc<Signal>>,
    body: Option<Job>,
    outcome: Option<Poll<()>>,
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut registry = self.registry.borrow_mut();
        let slot = &mut registry.jobs[self.index];
        if let Some(signal) = self.signal.take() {
            if self.outcome == Some(Poll::Pending) {
                if slot.cancelled {
                    signal.event(Event::Cancel);
                }
                if signal.local_event(Event::Pending, self.schedule) != Effect::Drop {
                    slot.phase = Phase::Pending(signal);
                    slot.body = self.body.take();
                    return;
                }
            } else if self.outcome.is_some() {
                signal.event(Event::Ready);
            } else {
                // An unwinding poll cannot publish a result or leave a wake due.
                let mut state = signal.state.lock().unwrap();
                *state = crate::state::retire(*state);
            }
            registry.spare = Some(signal);
        }
        let slot = &mut registry.jobs[self.index];
        let observer = slot.observer.take();
        if self.outcome == Some(Poll::Ready(())) && slot.attached {
            slot.phase = Phase::Done;
            slot.body = self.body.take();
        } else {
            registry.release(self.index);
        }
        drop(registry);
        drop(self.body.take());
        if let Some(waker) = observer {
            waker.wake();
        }
    }
}

/// An experimental single-owner executor that stores each future and its
/// result in one allocation. It reuses one wake signal between tasks that
/// finish on their first poll. Dropping it cancels unfinished tasks.
///
/// As with [`LocalExecutor`](crate::LocalExecutor), a task panic propagates
/// from the call that polled it, and the join handle reports [`Cancelled`].
#[derive(Default)]
pub struct Executor {
    schedule: Arc<Schedule>,
    registry: Rc<RefCell<Registry>>,
    driving: Cell<bool>,
}
impl Executor {
    /// Reserve n registry slots and FIFO entries plus one reusable signal.
    /// Concurrent pending tasks may need additional notification signals.
    pub fn with_capacity(n: usize) -> Self {
        let ex = Self::default();
        ex.schedule.ready.lock().unwrap().queue.reserve_exact(n);
        ex.registry.borrow_mut().jobs.reserve_exact(n);
        ex.registry.borrow_mut().spare = Some(Signal::new(&ex.schedule, 0));
        ex
    }
    /// Pin the future and its result in one allocation. An attached
    /// completed result keeps its slot occupied until joined or dropped.
    pub fn spawn_local<T: 'static>(&self, future: impl Future<Output = T> + 'static) -> Task<T> {
        let mut registry = self.registry.borrow_mut();
        let generation = next_generation(registry.generation).expect("compact identity exhausted");
        registry.generation = generation;
        let slot = Slot {
            generation,
            phase: Phase::Queued,
            body: Some(Box::pin(Storage {
                future: Some(future),
                output: None,
            })),
            observer: None,
            attached: true,
            cancelled: false,
        };
        let index = if let Some(index) = registry.free {
            let Phase::Vacant(next) = registry.jobs[index].phase else {
                unreachable!()
            };
            registry.free = next;
            registry.jobs[index] = slot;
            index
        } else {
            registry.jobs.push(slot);
            registry.jobs.len() - 1
        };
        drop(registry);
        self.schedule.ready.lock().unwrap().queue.push_back(index);
        Task {
            registry: self.registry.clone(),
            index,
            generation,
            marker: std::marker::PhantomData,
        }
    }

    /// Process one queued task or cancellation. Return false when idle.
    pub fn tick(&self) -> bool {
        let next = self.schedule.ready.lock().unwrap().queue.pop_front();
        let Some(index) = next else { return false };
        self.dispatch(index);
        true
    }
    fn dispatch(&self, index: usize) {
        let mut registry = self.registry.borrow_mut();
        let slot = &mut registry.jobs[index];
        let body = slot.body.take();
        let phase = std::mem::replace(&mut slot.phase, Phase::Polling);
        let signal = match phase {
            Phase::Queued if slot.cancelled => None,
            Phase::Queued => Some(registry.signal(&self.schedule, index)),
            Phase::Pending(signal) => {
                (signal.event(Event::Begin) == Effect::Poll).then_some(signal)
            }
            _ => unreachable!("unexpected compact ticket"),
        };
        drop(registry);
        let mut lease = Lease {
            schedule: &self.schedule,
            registry: &self.registry,
            index,
            signal,
            body,
            outcome: None,
        };
        if let Some(signal) = &lease.signal {
            let waker = Waker::from(signal.clone());
            lease.outcome = Some(crate::coop::scoped(|| {
                lease
                    .body
                    .as_mut()
                    .unwrap()
                    .as_mut()
                    .run(&mut Context::from_waker(&waker))
            }));
        }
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
        let waker = Waker::from(self.schedule.clone());
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        if let Poll::Ready(result) = crate::coop::scoped(|| future.as_mut().poll(&mut cx)) {
            return result;
        }
        loop {
            let mut ready = self.schedule.ready.lock().unwrap();
            while !ready.root && ready.queue.is_empty() {
                ready.parked = true;
                ready = self.schedule.available.wait(ready).unwrap();
                ready.parked = false;
            }
            // Preserve root-first dispatch. A root that returns Ready
            // must never consume a peer's queue entry.
            if !std::mem::take(&mut ready.root) {
                let index = ready.queue.pop_front().unwrap();
                drop(ready);
                self.dispatch(index);
                continue;
            }
            drop(ready);
            if let Poll::Ready(result) = crate::coop::scoped(|| future.as_mut().poll(&mut cx)) {
                return result;
            }
            self.tick();
        }
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        let count = self.registry.borrow().jobs.len();
        for id in 0..count {
            let mut registry = self.registry.borrow_mut();
            let slot = &registry.jobs[id];
            if matches!(slot.phase, Phase::Done | Phase::Vacant(_)) {
                continue;
            }
            if let Phase::Pending(signal) = &slot.phase {
                signal.event(Event::Cancel);
            }
            let old = registry.release(id);
            drop(registry);
            drop(old.body);
            if let Some(waker) = old.observer {
                waker.wake();
            }
        }
        self.schedule.ready.lock().unwrap().queue = VecDeque::new();
    }
}
