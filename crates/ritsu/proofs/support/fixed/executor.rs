//! A local FIFO executor. Only scheduling metadata crosses threads.

use crate::blocking::isolated;
use crate::hint_steps::probe_again;
use crate::io::{
    worker::{attend, Driver, Parker, Poller},
    IoDriver,
};
use crate::state::{
    apply, join, receipt::registration_plan, remote::withdraw, retire, Effect, Event, State,
};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::task::{Context, Poll, Wake, Waker};

#[path = "executor_output.rs"]
mod output;
pub(crate) use output::returning;

#[path = "turn.rs"]
mod turn;
use turn::{choose, Turn};
#[path = "dispatch_steps.rs"]
mod dispatch_steps;
use dispatch_steps::{enqueue_task, finish_pending, next_turn, release_index, take_job};
#[path = "notify_steps.rs"]
mod notify_steps;
pub(crate) use notify_steps::after_release;
#[path = "root_probe.rs"]
mod root_probe;
use root_probe::{announce, recheck, spin_allowance, OwnerWait};

/// The owner side of a private event queue for the experimental core.
pub trait LocalPoller {
    /// Wait for events or a sticky interrupt, then deliver the batch.
    fn park(&mut self);
    /// Check for events during busy dispatch. Return whether callbacks could run.
    #[cfg(feature = "internals")]
    fn turn(&mut self) -> bool;
}

impl LocalPoller for Poller {
    fn park(&mut self) {
        Poller::park(self)
    }
    #[cfg(feature = "internals")]
    fn turn(&mut self) -> bool {
        Poller::turn(self)
    }
}

enum Dispatch {
    Root,
    Task(Arc<Signal>),
}

#[derive(Default)]
struct Ready {
    tasks: VecDeque<Arc<Signal>>,
    root: bool,
    mode: OwnerWait,
}

#[derive(Default)]
struct Queue {
    ready: Mutex<Ready>,
    available: Condvar,
    announced: AtomicBool,
    // Set if the owner sleeps in its own readiness queue.
    parker: Option<Arc<Parker>>,
    #[cfg(feature = "internals")]
    external: Option<Waker>,
    #[cfg(all(test, target_os = "linux"))]
    interrupt: Option<Waker>,
}

impl Queue {
    fn enqueue(&self, signal: Arc<Signal>) {
        self.publish(|ready| enqueue_task(&mut ready.tasks, signal));
    }

    // Only the owner can wait. Test the flag under the same lock used by
    // Condvar::wait so we cannot miss a concurrent transition to sleep.
    fn update(&self, update: impl FnOnce(&mut Ready)) -> bool {
        let mut ready = self.ready.lock().unwrap();
        update(&mut ready);
        let (probing, parked) = announce(ready.mode);
        if probing {
            self.announced.store(true, Ordering::Relaxed);
        }
        #[cfg(all(test, target_os = "linux"))]
        if self.interrupt.is_some() {
            return true;
        }
        parked
    }

    fn notify(&self) {
        // Signal and queue locks must both be released before waking.
        #[cfg(all(test, target_os = "linux"))]
        if let Some(root) = &self.interrupt {
            root.wake_by_ref();
            return;
        }
        #[cfg(feature = "internals")]
        if let Some(waker) = &self.external {
            return waker.wake_by_ref();
        }
        if let Some(parker) = &self.parker {
            return parker.unpark();
        }
        self.available.notify_one();
    }

    fn publish(&self, update: impl FnOnce(&mut Ready)) {
        if self.update(update) {
            self.notify();
        }
    }

    fn wait<P: LocalPoller + ?Sized>(
        &self,
        budget: u16,
        misses: &mut u16,
        poller: &mut Option<&mut P>,
    ) -> Dispatch {
        let mut checked = false;
        let mut ready = self.ready.lock().unwrap();
        loop {
            let (turn, next) = next_turn(ready.root, &mut ready.tasks);
            match turn {
                Turn::Root => {
                    ready.root = false;
                    return Dispatch::Root;
                }
                Turn::Task => return Dispatch::Task(next.unwrap()),
                Turn::Park => {
                    if budget > 0 && !checked {
                        checked = true;
                        let mut left = spin_allowance(budget, *misses);
                        if left > 0 {
                            ready.mode = OwnerWait::Probing;
                            self.announced.store(false, Ordering::Relaxed);
                            drop(ready);
                            while left > 0 {
                                left = probe_again(
                                    left,
                                    false,
                                    self.announced.load(Ordering::Relaxed),
                                );
                                if left > 0 {
                                    std::hint::spin_loop();
                                }
                            }
                            ready = self.ready.lock().unwrap();
                            ready.mode = OwnerWait::Running;
                        }
                        if recheck(misses, ready.root, !matches!(ready.tasks.len(), 0)) {
                            continue;
                        }
                    }
                    ready.mode = OwnerWait::Parked;
                    ready = match poller {
                        // A publisher that sees Parked from here on leaves
                        // a notification, which ends or prevents the sleep.
                        Some(poller) => {
                            drop(ready);
                            poller.park();
                            self.ready.lock().unwrap()
                        }
                        None => self.available.wait(ready).unwrap(),
                    };
                    ready.mode = OwnerWait::Running;
                }
            }
        }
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
        let (effect, notify) = self.transition(event);
        if let Some(owner) = notify {
            owner.notify();
        }
        effect
    }

    // Keep insertion under the signal lock. Return the notification
    // obligation so the signal lock is free before notify_one.
    fn transition(self: &Arc<Self>, event: Event) -> (Effect, Option<Arc<Queue>>) {
        let mut state = self.state.lock().unwrap();
        let (next, effect, enqueue) = apply(*state, event);
        *state = next;
        if enqueue {
            if let Some(owner) = self.queue.upgrade() {
                if owner.update(|q| enqueue_task(&mut q.tasks, self.clone())) {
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
            owner.notify();
        }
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
        *state = retire(*state);
    }
}

/// The executor discarded the local task before it produced a result.
///
/// This includes a task that panicked. The panic itself propagates out of
/// the executor call that polled the task. Tasks on a
/// [`Runtime`](crate::Runtime) report [`JoinError`](crate::JoinError) instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

type Join<T> = join::Slot<Result<T, Cancelled>, Waker>;

struct Sender<T>(Rc<RefCell<Join<T>>>);

impl<T> Sender<T> {
    fn finish(&self, result: Result<T, Cancelled>) {
        let outcome = join::finish(&mut self.0.borrow_mut(), result);
        // Drop may run while the child is already unwinding. Never let an
        // observer or an abandoned output replace the original panic.
        match outcome {
            Ok(Some(waker)) => crate::primitives::wake_selected(waker),
            Ok(None) => {}
            Err(result) => {
                let _ = isolated(|| drop(result));
            }
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.finish(Err(Cancelled));
    }
}

struct Parts<T> {
    join: Rc<RefCell<Join<T>>>,
    signal: Arc<Signal>,
}

// The recycler is owner-local. Entries contain no payload, waker or future.
// Restrict retained memory even if a burst of tasks returns very large values.
type Spare = (Arc<Signal>, Rc<dyn Any>);
#[derive(Default)]
struct Recycler {
    available: RefCell<Vec<Spare>>,
    deferred: Cell<Option<Spare>>,
}

impl Recycler {
    fn acquire<T: 'static>(&self, id: usize, queue: &Arc<Queue>) -> Parts<T> {
        if let Some((mut signal, erased)) = self.available.borrow_mut().pop() {
            // Exclusive access is mandatory. A waker retained on another thread
            // must never gain access to a new task through the old signal.
            if let Some(inner) = Arc::get_mut(&mut signal) {
                inner.id = id;
                *inner.state.get_mut().unwrap() = State::Queued;
                let join = erased
                    .downcast::<RefCell<Join<T>>>()
                    .unwrap_or_else(|_| Rc::new(RefCell::new(Join::Waiting(None))));
                return Parts { join, signal };
            }
        }
        Parts {
            signal: Arc::new(Signal {
                id,
                state: Mutex::new(State::Queued),
                queue: Arc::downgrade(queue),
            }),
            join: Rc::new(RefCell::new(Join::Waiting(None))),
        }
    }

    fn release<T: 'static>(&self, mut parts: Parts<T>) {
        if std::mem::size_of::<Join<T>>() > 256 || self.available.borrow().len() >= 256 {
            return;
        }
        let Some(join) = Rc::get_mut(&mut parts.join) else {
            return;
        };
        debug_assert!(matches!(join.get_mut(), Join::Taken));
        *join.get_mut() = Join::Waiting(None);
        let mut cache = self.available.borrow_mut();
        // A producer using wake_by_ref may still hold the last alias.
        // Retry once on a later return. Never expose a shared signal.
        if let Some((mut old, empty)) = self.deferred.take() {
            if Arc::get_mut(&mut old).is_some() {
                cache.push((old, empty));
            }
        }
        if cache.len() < 256 {
            if Arc::get_mut(&mut parts.signal).is_some() {
                cache.push((parts.signal, parts.join));
            } else {
                self.deferred.set(Some((parts.signal, parts.join)));
            }
        }
    }
}

/// A local join handle. Dropping it requests cancellation unless detached.
///
/// A panic in the task is not returned here. It unwinds through the
/// [`LocalExecutor`] call that polled the task, and this handle then resolves
/// to [`Cancelled`].
#[must_use = "await or detach the task, otherwise it is cancelled"]
pub struct Task<T> {
    parts: Option<Parts<T>>,
    recycler: Rc<Recycler>,
}

impl<T> Task<T> {
    /// Request cancellation. A poll already in progress may still finish.
    pub fn abort(&self) {
        if let Some(parts) = &self.parts {
            parts.signal.apply(Event::Cancel);
        }
    }

    /// Keep the task running without observing its result.
    pub fn detach(mut self) {
        self.unregister();
    }

    fn unregister(&mut self) {
        if let Some(parts) = self.parts.take() {
            // An observer's waker may own a resource the child needs. Release
            // it immediately, after ending the borrow and outside all locks.
            let abandoned = withdraw(&mut parts.join.borrow_mut());
            let _ = isolated(|| drop(abandoned));
        }
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.abort();
        self.unregister();
    }
}

impl<T: 'static> Future for Task<T> {
    type Output = Result<T, Cancelled>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let parts = self.parts.as_ref().expect("polled a completed task");
        // Avoid a clone for already-completed tasks. A clone may itself
        // complete a task, so inspect the state again after that callback.
        let (keep, register) = {
            let slot = parts.join.borrow();
            let same = matches!(&*slot, Join::Waiting(Some(old)) if old.will_wake(cx.waker()));
            registration_plan(&slot, same)
        };
        if keep {
            return Poll::Pending;
        }
        let next = register.then(|| cx.waker().clone());
        let (previous, unused) = join::observe(&mut parts.join.borrow_mut(), next);
        let _ = isolated(|| drop(unused));
        match previous {
            Join::Waiting(observer) => {
                let _ = isolated(|| drop(observer));
                Poll::Pending
            }
            Join::Finished(result) => {
                let finished = self.parts.take().unwrap();
                self.recycler.release(finished);
                Poll::Ready(result)
            }
            Join::Taken => unreachable!(),
        }
    }
}

#[derive(Default)]
struct Registry {
    slots: Vec<Option<Job>>,
    free: Vec<usize>,
}

impl Drop for Registry {
    fn drop(&mut self) {
        // The owner is leaving. Retire each job and run all remaining
        // destructors before resuming a possible first failure.
        crate::primitives::run_batch(self.slots.iter_mut().filter_map(Option::take), drop);
    }
}

impl Registry {
    fn reserve(&mut self) -> usize {
        dispatch_steps::reserve_index(&mut self.slots, &mut self.free)
    }
}

// Keep the slot reserved across a reentrant spawn or tick. Return it on unwind.
struct Lease<'a> {
    registry: &'a RefCell<Registry>,
    index: usize,
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut registry = self.registry.borrow_mut();
        let Registry { slots, free } = &mut *registry;
        release_index(&slots[self.index], free, self.index);
    }
}

/// A single-owner executor accepting wakeups from any thread.
#[derive(Default)]
pub struct LocalExecutor {
    queue: Arc<Queue>,
    jobs: RefCell<Registry>,
    recycler: Rc<Recycler>,
    driving: Cell<bool>,
    poller: Option<RefCell<Poller>>,
    #[cfg(feature = "internals")]
    external: Option<RefCell<Box<dyn LocalPoller>>>,
}

impl LocalExecutor {
    /// Create an empty executor on the current thread. The reactor thread
    /// waits for its sockets. See [`Self::with_io_driver`] for the other way,
    /// which is the default of a [`Runtime`](crate::Runtime).
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty executor that waits for sockets as selected.
    ///
    /// With [`IoDriver::Worker`], [`Self::run_until`] waits for the sockets
    /// of its tasks itself. [`Self::tick`] alone does not, so sockets used
    /// there stay with the reactor thread. If the setup fails, the executor
    /// uses the reactor thread. See [`Self::polls_io`].
    pub fn with_io_driver(driver: IoDriver) -> Self {
        Self::with_driver(match driver {
            IoDriver::Worker => Driver::new().ok(),
            IoDriver::ReactorThread => None,
        })
    }

    pub(crate) fn with_driver(driver: Option<Driver>) -> Self {
        let poller = driver.map(Poller::new);
        Self {
            queue: Arc::new(Queue {
                parker: poller.as_ref().map(|p| p.parker().clone()),
                ..Queue::default()
            }),
            poller: poller.map(RefCell::new),
            ..Self::default()
        }
    }

    /// Whether [`Self::run_until`] waits for sockets on the calling thread.
    pub fn polls_io(&self) -> bool {
        self.poller.is_some()
    }

    #[cfg(feature = "internals")]
    pub(crate) fn external(poller: impl LocalPoller + 'static, interrupt: Waker) -> Self {
        Self {
            queue: Arc::new(Queue {
                external: Some(interrupt),
                ..Queue::default()
            }),
            external: Some(RefCell::new(Box::new(poller))),
            ..Self::default()
        }
    }

    // The private Linux fixture only drives this queue via tick().
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn interruptible(root: Waker) -> Self {
        Self {
            queue: Arc::new(Queue {
                interrupt: Some(root),
                ..Queue::default()
            }),
            ..Self::default()
        }
    }

    /// Queue a future without polling it. Each task has a unique signal even when storage is reused.
    ///
    /// The number of tasks has no limit. If a client can cause one, take a permit of a
    /// [`Semaphore`](crate::primitives::Semaphore) first and keep it in the future.
    pub fn spawn_local<T: 'static>(&self, future: impl Future<Output = T> + 'static) -> Task<T> {
        let mut registry = self.jobs.borrow_mut();
        let id = registry.reserve();
        let parts = self.recycler.acquire(id, &self.queue);
        let signal = &parts.signal;
        let sender = Sender(parts.join.clone());
        let job = Job {
            signal: signal.clone(),
            future: Box::pin(returning(future, move |value| sender.finish(Ok(value)))),
        };
        dispatch_steps::install_job(&mut registry.slots[id], job);
        drop(registry);
        self.queue.enqueue(signal.clone());
        Task {
            parts: Some(parts),
            recycler: self.recycler.clone(),
        }
    }

    // Worker submissions already own cancellation and result channels. Keep
    // their original allocation and avoid creating a second local join handle.
    pub(crate) fn admit(&self, future: Pin<Box<dyn Future<Output = ()>>>) {
        let mut registry = self.jobs.borrow_mut();
        let id = registry.reserve();
        let signal = Arc::new(Signal {
            id,
            state: Mutex::new(State::Queued),
            queue: Arc::downgrade(&self.queue),
        });
        let job = Job {
            signal: signal.clone(),
            future,
        };
        dispatch_steps::install_job(&mut registry.slots[id], job);
        drop(registry);
        self.queue.enqueue(signal);
    }

    /// Process one queued task or cancellation. Return false when idle.
    pub fn tick(&self) -> bool {
        self.step(|| ())
    }

    fn step(&self, look: impl FnOnce()) -> bool {
        // Never hold the queue lock or registry borrow across a poll or drop.
        let (_, next) = next_turn(false, &mut self.queue.ready.lock().unwrap().tasks);
        let Some(signal) = next else {
            return false;
        };
        self.dispatch(signal, look);
        true
    }

    // The look can queue other tasks. It comes before a task that woke itself
    // returns to the queue, so events keep their place ahead of that task.
    fn dispatch(&self, signal: Arc<Signal>, look: impl FnOnce()) {
        let mut job = {
            let mut registry = self.jobs.borrow_mut();
            let slot = &mut registry.slots[signal.id];
            let same = slot
                .as_ref()
                .is_some_and(|job| Arc::ptr_eq(&job.signal, &signal));
            let Some(job) = take_job(slot, same) else {
                drop(registry);
                return look();
            };
            job
        };
        let lease = Lease {
            registry: &self.jobs,
            index: signal.id,
        };
        if signal.apply(Event::Begin) == Effect::Poll {
            let waker = Waker::from(signal);
            let mut cx = Context::from_waker(&waker);
            let result = crate::coop::scoped(|| job.future.as_mut().poll(&mut cx));
            look();
            match result {
                Poll::Ready(()) => {
                    job.signal.apply(Event::Ready);
                }
                Poll::Pending => {
                    let effect = job.signal.apply(Event::Pending);
                    let discarded =
                        finish_pending(&mut self.jobs.borrow_mut().slots[lease.index], job, effect);
                    // A cancelled future can run arbitrary code in its destructor.
                    drop(discarded);
                }
            }
        } else {
            look();
        }
    }

    /// Drive local tasks until the root future finishes. Task panics propagate.
    ///
    /// # Panics
    /// Panics if called recursively on the same executor.
    pub fn run_until<F: Future>(&self, future: F) -> F::Output {
        self.run_until_with_spin_budget(future, 0)
    }

    /// Drive the root with bounded probing before a blocking wait.
    /// A nonzero budget allows up to that many relaxed hint loads per idle
    /// episode. Repeated misses disable probing until the next sample.
    /// This trades CPU time for shorter cross-thread handoffs. Zero is
    /// equivalent to [`Self::run_until`].
    ///
    /// # Panics
    /// Panics if called recursively on the same executor.
    pub fn run_until_with_spin_budget<F: Future>(&self, future: F, budget: u16) -> F::Output {
        self.run_until_stopped(future, budget, || false)
    }

    /// Like [`Self::run_until_with_spin_budget`]. Once `stopped` returns true
    /// the root must finish on its next poll. No task is polled before that.
    /// It is only called after a look that could run callbacks.
    pub(crate) fn run_until_stopped<F: Future>(
        &self,
        future: F,
        budget: u16,
        stopped: impl Fn() -> bool,
    ) -> F::Output {
        assert!(!self.driving.replace(true), "nested run_until");
        let mut misses = 0;
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _reset = Reset(&self.driving);
        let mut poller = self.poller.as_ref().map(RefCell::borrow_mut);
        // Released after the root future, also on unwind.
        let _attending = attend(poller.as_deref());
        #[cfg(not(feature = "internals"))]
        let mut poller = poller.as_deref_mut();
        #[cfg(feature = "internals")]
        let mut external = self.external.as_ref().map(RefCell::borrow_mut);
        #[cfg(feature = "internals")]
        let mut poller = match external.as_deref_mut() {
            Some(other) => Some(other.as_mut()),
            None => poller.as_deref_mut().map(|p| p as &mut dyn LocalPoller),
        };
        let waker = Waker::from(self.queue.clone());
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        self.queue.wake_by_ref();
        loop {
            let next = self.queue.wait(budget, &mut misses, &mut poller);
            let mut look = || poller.as_mut().is_some_and(|poller| poller.turn());
            match next {
                Dispatch::Task(signal) => self.dispatch(signal, || {
                    look();
                }),
                Dispatch::Root => {
                    loop {
                        if let Poll::Ready(value) =
                            crate::coop::scoped(|| future.as_mut().poll(&mut cx))
                        {
                            return value;
                        }
                        // A callback may have blocked across shutdown.
                        if !(look() && stopped()) {
                            break;
                        }
                    }
                    // Give a runnable peer a turn even if the root woke itself.
                    self.step(|| {
                        look();
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod deferred_tests {
    use super::*;

    #[test]
    fn deferred_waker_requires_unique_ownership_at_later_return() {
        for escaped in [false, true] {
            let owner = LocalExecutor::new();
            let task = owner.spawn_local(async { 1usize });
            let alias = task.parts.as_ref().unwrap().signal.clone();
            let id = Arc::as_ptr(&alias);
            assert_eq!(owner.run_until(task), Ok(1));
            assert!(owner.recycler.available.borrow().is_empty());
            let next = owner.spawn_local(async { 2usize });
            assert_ne!(Arc::as_ptr(&next.parts.as_ref().unwrap().signal), id);
            let retained = escaped.then(|| alias.clone());
            drop(alias);
            assert_eq!(owner.run_until(next), Ok(2));
            let cache = owner.recycler.available.borrow();
            assert_eq!(cache.iter().any(|(s, _)| Arc::as_ptr(s) == id), !escaped);
            drop(cache);
            if let Some(signal) = retained {
                signal.wake();
                assert!(!owner.tick());
            }
        }
    }

    #[test]
    fn deferred_observer_reuses_lease_before_retiring_body_returns() {
        // Model the outer Submitted future returning Ready on a disarmed
        // poll. Its payload remains alive until the Job fields are dropped.
        struct Retiring {
            owner: std::rc::Weak<LocalExecutor>,
            completed: Rc<Cell<bool>>,
            early: bool,
            unwind: bool,
            polled: bool,
        }

        impl Future for Retiring {
            type Output = ();

            fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
                if self.polled {
                    return Poll::Ready(());
                }
                self.polled = true;
                if self.early {
                    cx.waker().wake_by_ref();
                }
                Poll::Pending
            }
        }

        impl Drop for Retiring {
            fn drop(&mut self) {
                let Some(owner) = self.owner.upgrade() else {
                    return;
                };
                let completed = self.completed.clone();
                owner.admit(Box::pin(async move { completed.set(true) }));
                if self.unwind {
                    panic!("retired after reentry");
                }
            }
        }

        fn resident(owner: &LocalExecutor) -> Arc<Signal> {
            let registry = owner.jobs.borrow();
            registry.slots[0].as_ref().unwrap().signal.clone()
        }

        for (early, unwind) in [(false, false), (true, false), (false, true), (true, true)] {
            let owner = Rc::new(LocalExecutor::new());
            let completed = Rc::new(Cell::new(false));
            owner.admit(Box::pin(Retiring {
                owner: Rc::downgrade(&owner),
                completed: completed.clone(),
                early,
                unwind,
                polled: false,
            }));
            let old = resident(&owner);
            assert!(owner.tick());
            if !early {
                old.wake_by_ref();
            }
            let outcome = isolated(|| owner.tick());
            assert_eq!(outcome, if unwind { Err(()) } else { Ok(true) });
            assert_eq!(*old.state.lock().unwrap(), State::Terminal);
            let new = resident(&owner);
            assert!(!Arc::ptr_eq(&old, &new));
            assert!(owner.jobs.borrow().free.is_empty());

            // Directly inject the obsolete deque entry to exercise the
            // identity check even though ordinary late wakes are inert.
            old.wake_by_ref();
            owner.dispatch(old, || ());
            assert!(!completed.get());
            assert!(owner.tick());
            assert!(completed.get());
            assert!(!owner.tick());
            assert_eq!(owner.jobs.borrow().free, [0]);
        }
    }

    #[test]
    fn deferred_observer_last_cache_place_rechecks_signal_before_reuse() {
        for retained in [false, true] {
            let owner = LocalExecutor::new();
            let fill: Vec<_> = (0..255).map(|_| owner.spawn_local(async {})).collect();
            let prior = owner.spawn_local(async { 17u32 });
            let wide = owner.spawn_local(async { [3u8; 257] });
            let shared = owner.spawn_local(async { 23u32 });
            let join_alias = shared.parts.as_ref().unwrap().join.clone();
            let current = owner.spawn_local(async { 29u32 });
            let alias = prior.parts.as_ref().unwrap().signal.clone();
            let old_id = Arc::as_ptr(&alias);
            let current_id = Arc::as_ptr(&current.parts.as_ref().unwrap().signal);

            for task in fill {
                assert_eq!(owner.run_until(task), Ok(()));
            }
            assert_eq!(owner.run_until(prior), Ok(17));
            assert_eq!(owner.recycler.available.borrow().len(), 255);
            let escaped = retained.then(|| alias.clone());
            drop(alias);
            // The old signal may already be exclusive. Ineligible
            // returns cannot consume its one opportunity for a retry.
            assert_eq!(owner.run_until(wide), Ok([3u8; 257]));
            assert_eq!(owner.recycler.available.borrow().len(), 255);
            assert_eq!(owner.run_until(shared), Ok(23));
            assert_eq!(owner.recycler.available.borrow().len(), 255);
            assert!(matches!(*join_alias.borrow(), Join::Taken));
            drop(join_alias);
            assert_eq!(owner.run_until(current), Ok(29));
            assert_eq!(owner.recycler.available.borrow().len(), 256);
            assert!(owner.recycler.deferred.take().is_none());

            // The retry has priority. A still-shared signal loses the
            // place to the newer return. The join type changes either way.
            let next = owner.spawn_local(async { String::from("new") });
            let chosen = Arc::as_ptr(&next.parts.as_ref().unwrap().signal);
            assert_eq!(chosen, if retained { current_id } else { old_id });
            if let Some(stale) = escaped {
                stale.wake();
            }
            assert_eq!(owner.run_until(next).unwrap(), "new");
            assert!(!owner.tick());
        }
    }

    #[test]
    fn deferred_observer_remote_alias_cannot_reach_later_residents() {
        let owner = LocalExecutor::new();
        let export = std::future::poll_fn(|cx| Poll::Ready(cx.waker().clone()));
        let initial = owner.spawn_local(export);
        let blocked = Arc::as_ptr(&initial.parts.as_ref().unwrap().signal);
        let alias = owner.run_until(initial).unwrap();
        let (start, next) = std::sync::mpsc::sync_channel(0);
        let (done, finish) = std::sync::mpsc::sync_channel(0);
        let remote = std::thread::spawn(move || {
            while next.recv().is_ok() {
                alias.wake_by_ref();
                if done.send(()).is_err() {
                    break;
                }
            }
        });

        for _ in 0..8 {
            let task = owner.spawn_local(std::future::pending::<()>());
            let signal = &task.parts.as_ref().unwrap().signal;
            assert_eq!(signal.id, 0);
            assert_ne!(Arc::as_ptr(signal), blocked);
            assert!(owner.tick());
            start.send(()).unwrap();
            finish.recv().unwrap();
            assert!(!owner.tick());
            task.abort();
            assert_eq!(owner.run_until(task), Err(Cancelled));
        }
        drop(start);
        remote.join().unwrap();
        assert!(!owner.tick());
    }

    thread_local! {
        static ON_WAKE: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    }
    struct Observer;
    impl Wake for Observer {
        fn wake(self: Arc<Self>) {
            ON_WAKE.with(Cell::take).unwrap()();
        }
    }

    #[test]
    fn deferred_observer_consumes_join_inside_sender_callback() {
        for cancel in [false, true] {
            let owner = Rc::new(LocalExecutor::new());
            let mut job = owner.spawn_local(async { 41usize });
            let old = Rc::as_ptr(&job.parts.as_ref().unwrap().join);
            let waker = Waker::from(Arc::new(Observer));
            let mut cx = Context::from_waker(&waker);
            assert!(Pin::new(&mut job).poll(&mut cx).is_pending());
            if cancel {
                job.abort();
            }

            let next = Rc::new(Cell::new(None));
            let replacement = next.clone();
            let local = owner.clone();
            ON_WAKE.with(|slot| {
                slot.set(Some(Box::new(move || {
                    let mut cx = Context::from_waker(Waker::noop());
                    let seen = Pin::new(&mut job).poll(&mut cx);
                    let expected = if cancel { Err(Cancelled) } else { Ok(41) };
                    assert_eq!(seen, Poll::Ready(expected));
                    // The sender still owns the join until this callback returns.
                    assert!(local.recycler.available.borrow().is_empty());
                    assert!(local.recycler.deferred.take().is_none());
                    let new = local.spawn_local(async { 92usize });
                    assert_ne!(Rc::as_ptr(&new.parts.as_ref().unwrap().join), old);
                    replacement.set(Some(new));
                })));
            });
            assert!(owner.tick());
            assert!(ON_WAKE.with(Cell::take).is_none());
            assert_eq!(owner.run_until(next.take().unwrap()), Ok(92));
            assert!(!owner.tick());
        }
    }

    #[test]
    fn deferred_observer_abandons_result_with_reentrant_panicking_drop() {
        struct Output {
            owner: Rc<LocalExecutor>,
            completed: Rc<Cell<usize>>,
        }

        impl Drop for Output {
            fn drop(&mut self) {
                let count = self.completed.clone();
                let nested = self.owner.spawn_local(async move {
                    count.set(count.get() + 1);
                });
                assert!(self.owner.tick());
                nested.detach();
                panic!("discarding the result");
            }
        }

        for (early, detach) in [(true, true), (false, true), (false, false)] {
            let owner = Rc::new(LocalExecutor::new());
            let completed = Rc::new(Cell::new(0));
            let output = Output {
                owner: owner.clone(),
                completed: completed.clone(),
            };
            let mut task = owner.spawn_local(async move { output });
            let waker = Waker::from(Arc::new(Observer));
            let mut cx = Context::from_waker(&waker);
            assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
            if early {
                task.detach();
            } else {
                ON_WAKE.with(|slot| {
                    slot.set(Some(Box::new(move || {
                        if detach {
                            task.detach();
                        } else {
                            drop(task);
                        }
                    })));
                });
            }
            assert!(owner.tick());
            assert_eq!(completed.get(), 1);
            assert!(ON_WAKE.with(Cell::take).is_none());
            assert!(!owner.tick());
        }
    }
}
