//! Workers with a queue each, whose tasks can move.
//!
//! | Rule | Where |
//! | --- | --- |
//! | A worker takes tasks from the front of its own queue, movable and pinned ones in turn | `Queue::pop` |
//! | A wake or spawn on a worker stays there. One from outside goes to the workers in turn | `Shared::schedule` |
//! | Each worker takes events from its own shard | `Driver::look` |
//! | Work is spare if two or more movable tasks wait, or one behind a turn that has begun. Only spare work wakes a sleeper | `Pile` |
//! | A worker without work takes half of the movable tasks of another one | `Shared::steal` |
//! | One lookout watches for stalled workers and makes their work visible | `Driver::watch` |
//! | No thread holds two queue locks, and none runs code of a user | everywhere |
//!
//! A worker that ends hands everything over first. See `Shared::retire`. The end of the whole runtime
//! has the steps R, W, F, D and E of `docs/task-core-prototype.md`, and the rules are in
//! `closing`.
use crate::{
    base::budget,
    closing::{self, Bell, Exits, Kind, Phase, Roll, Rolls, Stage, Toll},
    driver::{Alarm, Driver, Scratch},
    marks::{Attend, Empty, Me, Pile, Queued},
    park::Parker,
    probe::Probe,
    room::{NoRoom, Room, Take},
    scope::Limit,
    slab::Slab,
    sleep::{Duty, Sleeper},
    sys::{
        self,
        sync::{
            atomic::{
                AtomicU32, AtomicUsize,
                Ordering::{Relaxed, SeqCst},
            },
            Arc, Mutex, MutexGuard,
        },
    },
    task::{self, Handle, JoinError, Later, Reference, Runnable, Schedule},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    io,
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

mod inspect;
pub use inspect::Inventory;

/// The most tasks taken from another worker at once, half of its queue otherwise.
const HAUL: usize = 32;
/// Events taken from the kernel at once.
const BATCH: usize = 128;
/// Tasks that a worker cancels at its end without a pause.
const PORTION: usize = if cfg!(ritsu_model) { 2 } else { 64 };
/// A busy worker looks for events after this many turns or this time, whichever is
/// first. The time matters for long turns: 64 of 100 µs each would take 6.4 ms.
const LOOK_AT_EVENTS: u32 = 64;
/// One bit for each in a word. `Duty` needs the same.
const MOST_WORKERS: usize = 64;
const LOOK_AFTER: Duration = Duration::from_micros(50);
/// Shard assistance needs two observations. Published work shortens this.
const WATCH: Option<Duration> = Some(Duration::from_millis(4));
/// How often in a row the slot for the latest wake is served first.
#[cfg(feature = "wake-slot")]
const STREAK: u8 = 3;

/// What happened, for the measurements. Without the feature `counters` nothing is counted.
#[derive(Clone, Copy, Debug)]
pub enum Count {
    /// A sleeper was called for spare work or for the role of the driver.
    Calls,
    /// Tasks that went to another worker.
    Moves,
    /// A worker left the event queue, and another one was called for it.
    Handovers,
    /// A worker went to sleep.
    Sleeps,
    /// A worker looked at the others because the time had come.
    Looks,
    /// A worker left its sleep when nobody else had a limit, and woke another sleeper.
    Relieved,
    /// Another worker was awake at a look, so its state was read.
    Reads,
    /// A sleep ended because of its limit.
    Limits,
    /// The lock of a task queue was taken.
    Locks,
    /// Somebody else had it at that moment.
    Contended,
    /// The lock of the table of sources, which all workers share.
    SourceLocks,
    /// Somebody else had it at that moment.
    SourcesContended,
    /// Events or timers were delivered.
    Batches,
    /// The shortest and the longest queue at each delivery, summed up.
    Shortest,
    Longest,
    /// A delivery took the lock of the queue of another worker.
    Pushes,
    /// Somebody else had it at that moment.
    PushesContended,
    /// Tasks that a delivery gave to another worker.
    Pushed,
    /// Tasks inserted in a worker's shared queues, including transfers.
    QueueEntries = 77,
    /// Callbacks claimed by workers, not the lookout.
    WorkerCallbacks = 79,
    /// Sole readiness wakes selected without insertion.
    Direct,
    /// Locks taken to shorten an inspection deadline.
    CoverLocks,
    /// Runtime wakers cloned to identify the polling task.
    OriginalClones,
}

#[cfg(feature = "counters")]
pub use crate::metrics::counts;

#[inline(always)]
pub(crate) fn count(_what: Count, _by: usize) {
    #[cfg(feature = "counters")]
    crate::metrics::add(_what as usize, _by as u64);
}

/// Lock, and count it and whether somebody else had the lock.
#[inline(always)]
pub(crate) fn lock_counted<T>(
    mutex: &Mutex<T>,
    _taken: Count,
    _contended: Count,
) -> MutexGuard<'_, T> {
    #[cfg(feature = "counters")]
    {
        count(_taken, 1);
        if let Ok(guard) = mutex.try_lock() {
            return guard;
        }
        count(_contended, 1);
    }
    // No code of a user runs under these locks, so they are never poisoned.
    mutex.lock().unwrap()
}

/// The place of a task that no list has. It was refused before.
const UNLISTED: u32 = u32::MAX;

/// What each task knows about the runtime.
pub(crate) struct Header {
    #[cfg(feature = "counters")]
    pub(crate) stamp: crate::metrics::Stamp,
    home: Arc<Home>,
    /// Its place in the list of its home. Written once, before anyone else has the
    /// task.
    slot: AtomicU32,
    pinned: bool,
    /// It has one of the places of the runtime, if that has a limit.
    seated: bool,
    /// None costs one branch wherever it matters.
    limit: Option<std::sync::Arc<Limit>>,
}

/// The worker that lists a task. A task keeps one of these and not the runtime
/// itself, so that spawning on two workers does not share a counter.
pub(crate) struct Home {
    pub(crate) worker: usize,
    pub(crate) shared: Arc<Shared>,
}

/// What was in the list, and whether a shutdown has to hear of it.
type Forgotten = Option<(Option<Reference<Header>>, Toll)>;

#[derive(Default)]
struct Queue {
    movable: VecDeque<Runnable<Header>>,
    pinned: VecDeque<Runnable<Header>>,
    #[cfg(feature = "wake-slot")]
    latest: Option<Runnable<Header>>,
    #[cfg(feature = "wake-slot")]
    streak: u8,
    /// Whose turn it is if both queues have tasks.
    pinned_next: bool,
    /// Every task spawned here that has not ended, wherever it is.
    roll: Roll<Reference<Header>>,
    /// The worker has ended. Nothing can be queued any more.
    closed: bool,
}

// Neighbours on one cache line would slow each other down.
#[repr(align(128))]
struct Worker {
    number: usize,
    queue: Mutex<Queue>,
    /// Changes with each turn, so that others can see whether this one is stuck.
    turns: AtomicU32,
    /// Movable tasks and all tasks in the queue. Only hints outside the lock.
    movable: AtomicUsize,
    queued: AtomicUsize,
    /// The length of the queue without a lock. Only the worker writes it.
    pinned: AtomicUsize,
}

/// Deterministic cuts in the simulated worker only.
#[cfg(ritsu_model = "shuttle")]
#[derive(Clone, Copy, PartialEq)]
pub enum Cut {
    Parking,
    Delivering,
    Selected,
}

pub(crate) struct Shared {
    #[cfg(ritsu_model = "shuttle")]
    cut: std::sync::Mutex<Option<(Cut, Arc<shuttle::sync::Barrier>)>>,
    workers: Box<[Worker]>,
    pub(crate) driver: Driver,
    /// The next worker for a task from outside.
    turn: AtomicUsize,
    phase: Phase,
    bell: Bell,
    haul: usize,
    batch: usize,
    helpers: Exits,
    exits: std::sync::Arc<Exits>,
    probe: Probe,
    /// The places for tasks, if the runtime has a limit. Each worker keeps some.
    seats: Option<std::sync::Arc<Room>>,
}

/// All workers of a runtime, in any order. Loom has no `Arc` of a slice.
type Homes = std::sync::Arc<[Arc<Home>]>;

/// What a worker keeps for itself.
struct Own {
    me: usize,
    scratch: Scratch,
}

/// The current thread as a worker.
struct Current {
    /// Pinned tasks that this worker queued itself. No lock, because nobody else may run
    /// them. Those that others woke come through the queue with the lock.
    pinned: RefCell<VecDeque<Runnable<Header>>>,
    /// All pinned tasks of this worker that have not ended.
    pinned_live: RefCell<Slab<Reference<Header>>>,
    pinned_count: Cell<usize>,
    /// W1 is done.
    told: Cell<bool>,
    home: Arc<Home>,
    homes: Homes,
    /// A task of this worker that has ended. Its place in the list is cleared with
    /// the next use of the lock.
    ended: Cell<Option<u32>>,
    /// Only during a movable task's poll. A nested block_on hides CURRENT.
    original: RefCell<Option<Waker>>,
    selecting: Cell<bool>,
    selected: Cell<Option<Runnable<Header>>>,
    /// The scope of the running task.
    limit: RefCell<Option<std::sync::Arc<Limit>>>,
}

#[allow(
    clippy::missing_const_for_thread_local,
    reason = "the models do not support it"
)]
mod local {
    use super::*;
    sys::thread_local! {
        pub(super) static CURRENT: RefCell<Option<Rc<Current>>> = RefCell::new(None);
        /// The runtime of a thread that is not one of its workers.
        pub(super) static OUTSIDE: RefCell<Option<Homes>> = RefCell::new(None);
        /// The scope of a task that is inside of a `block_on`, where its worker counts as outside.
        pub(super) static BLOCKED: RefCell<Option<std::sync::Arc<Limit>>> = RefCell::new(None);
    }
}
use local::{BLOCKED, CURRENT, OUTSIDE};

// None outside of a worker, and while the thread ends.
fn current() -> Option<Rc<Current>> {
    CURRENT
        .try_with(|current| current.borrow().clone())
        .ok()
        .flatten()
}

/// The closure catches poll panics. A nested Runnable masks the outer task too.
pub(crate) fn with_original<T>(
    header: &dyn std::any::Any,
    waker: &Waker,
    poll: impl FnOnce() -> T,
) -> T {
    let Some(worker) = current() else {
        return poll();
    };
    let original = header
        .downcast_ref::<Header>()
        .filter(|h| !h.pinned)
        .map(|_| {
            count(Count::OriginalClones, 1);
            waker.clone()
        });
    let previous = worker.original.replace(original);
    let result = poll();
    worker.original.replace(previous);
    result
}

pub(crate) fn waiter(home: &Home, supplied: &Waker) -> crate::source::Waiter {
    let original = current()
        .filter(|worker| Arc::ptr_eq(&worker.home.shared, &home.shared))
        .and_then(|worker| {
            worker
                .original
                .borrow()
                .as_ref()
                .filter(|w| w.will_wake(supplied))
                .cloned()
        });
    // A foreign clone may run arbitrary code. Hold no borrow across it.
    crate::source::Waiter {
        direct: original.is_some(),
        waker: original.unwrap_or_else(|| supplied.clone()),
    }
}

/// The scope of the running task. Without one this touches nothing atomic.
pub(crate) fn current_limit() -> Option<std::sync::Arc<Limit>> {
    limit_of(current().as_deref())
}

fn limit_of(current: Option<&Current>) -> Option<std::sync::Arc<Limit>> {
    match current {
        Some(current) => current.limit.borrow().clone(),
        None => {
            let limit = BLOCKED.try_with(|limit| limit.borrow().clone());
            limit.ok().flatten()
        }
    }
}

/// The worker whose driver serves the current thread, and the number of the thread if it
/// is a worker itself.
pub(crate) fn nearest() -> io::Result<(Arc<Home>, Option<usize>)> {
    if let Some(current) = current() {
        return Ok((current.home.clone(), Some(current.home.worker)));
    }
    let homes = OUTSIDE.try_with(|homes| homes.borrow().clone());
    let homes = homes.ok().flatten();
    let homes = homes.ok_or_else(|| io::Error::other("there is no runtime on this thread"))?;
    let next = homes[0].shared.turn.fetch_add(1, Relaxed) % homes.len();
    Ok((homes[next].clone(), None))
}

impl Current {
    /// Whether W1 is next, once the runtime refuses.
    fn may_tell(&self) -> bool {
        !self.told.get() && self.pinned_count.get() == 0
    }

    fn list_pinned(&self, task: &Runnable<Header>) {
        let slot = self.pinned_live.borrow_mut().insert(task.reference());
        self.pinned_count.set(self.pinned_count.get() + 1);
        task.header().slot.store(slot, Relaxed);
    }

    /// Queue a pinned task of this worker, on this worker.
    fn push_pinned(&self, task: Runnable<Header>) {
        let mut pinned = self.pinned.borrow_mut();
        pinned.push_back(task);
        let count = &self.home.shared.workers[self.home.worker].pinned;
        count.store(pinned.len(), Relaxed);
    }

    fn pop_pinned(&self) -> Option<Runnable<Header>> {
        let mut pinned = self.pinned.borrow_mut();
        let task = pinned.pop_front()?;
        let count = &self.home.shared.workers[self.home.worker].pinned;
        count.store(pinned.len(), Relaxed);
        Some(task)
    }
}

impl Queue {
    fn len(&self) -> usize {
        self.movable() + self.pinned.len()
    }

    fn movable(&self) -> usize {
        #[cfg(feature = "wake-slot")]
        return self.movable.len() + usize::from(self.latest.is_some());
        #[cfg(not(feature = "wake-slot"))]
        self.movable.len()
    }

    fn pop(&mut self) -> Option<Runnable<Header>> {
        #[cfg(feature = "wake-slot")]
        if self.streak < STREAK || self.movable.is_empty() && self.pinned.is_empty() {
            if let Some(task) = self.latest.take() {
                self.streak = self.streak.saturating_add(1);
                return Some(task);
            }
        }
        #[cfg(feature = "wake-slot")]
        {
            self.streak = 0;
        }
        let pinned = self.pinned_next;
        self.pinned_next = !pinned;
        let (first, second) = if pinned {
            (&mut self.pinned, &mut self.movable)
        } else {
            (&mut self.movable, &mut self.pinned)
        };
        first.pop_front().or_else(|| second.pop_front())
    }

    // The oldest ones, because they have waited longest.
    fn take_half(&mut self, most: usize) -> Vec<Runnable<Header>> {
        self.take(self.movable().div_ceil(2).min(most))
    }

    fn take(&mut self, count: usize) -> Vec<Runnable<Header>> {
        let from_queue = count.min(self.movable.len());
        #[allow(unused_mut)]
        let mut taken: Vec<_> = self.movable.drain(..from_queue).collect();
        #[cfg(feature = "wake-slot")]
        if taken.len() < count {
            taken.extend(self.latest.take());
        }
        taken
    }

    /// F1: a task has ended. Ring for the toll after the lock, and drop the reference.
    #[must_use = "a waiting shutdown would not hear of it"]
    fn forget(&mut self, slot: Option<u32>) -> Forgotten {
        slot.map(|slot| self.roll.leave(slot))
    }
}

/// The lock of a queue. The hints are written when it is released.
struct Locked<'a> {
    queue: MutexGuard<'a, Queue>,
    worker: &'a Worker,
}
impl Locked<'_> {
    /// Whether there is a movable task. If not, then the offer of this queue is over.
    fn has_offer(&mut self, duty: &Duty) -> bool {
        let found = self.queue.movable() > 0;
        if !found {
            duty.withdraw(Empty::seen(self.worker.number, &mut self.queue));
        }
        found
    }

    /// Whether others may take something after tasks were added.
    fn pile(&self) -> Pile {
        Pile::grown(self.worker.number, self.queue.movable())
    }

    // Tasks are added to a queue only here.
    fn push(&mut self, task: Runnable<Header>) -> Queued {
        count(Count::QueueEntries, 1);
        if task.header().pinned {
            self.queue.pinned.push_back(task);
        } else {
            self.queue.movable.push_back(task);
        }
        Queued::at(self.worker.number)
    }

    /// A task that was woken by this worker.
    fn push_woken(&mut self, task: Runnable<Header>) -> Queued {
        #[cfg(feature = "wake-slot")]
        if !task.header().pinned {
            count(Count::QueueEntries, 1);
            if let Some(before) = self.queue.latest.replace(task) {
                self.queue.movable.push_back(before);
            }
            return Queued::at(self.worker.number);
        }
        self.push(task)
    }

    /// Several movable tasks.
    fn extend(&mut self, tasks: impl IntoIterator<Item = Runnable<Header>>) -> Queued {
        self.queue.movable.extend(tasks);
        Queued::at(self.worker.number)
    }
}
impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.worker.movable.store(self.queue.movable(), SeqCst);
        self.worker.queued.store(self.queue.len(), Relaxed);
    }
}

impl Worker {
    fn new(number: usize) -> Self {
        Self {
            number,
            queue: Mutex::default(),
            turns: AtomicU32::new(0),
            movable: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            pinned: AtomicUsize::new(0),
        }
    }

    fn lock(&self) -> Locked<'_> {
        Locked {
            queue: lock_counted(&self.queue, Count::Locks, Count::Contended),
            worker: self,
        }
    }
}

impl Schedule for Header {
    fn aborted(&self) -> JoinError {
        match &self.limit {
            Some(limit) if limit.is_over() => JoinError::Late,
            // The runtime has refused it.
            _ if self.slot.load(Relaxed) == UNLISTED => JoinError::Closed,
            _ => JoinError::Cancelled,
        }
    }

    fn schedule(task: Runnable<Self>) {
        // The clone keeps the runtime alive, because the task can end meanwhile.
        let home = task.header().home.clone();
        home.shared.schedule(task);
    }

    fn finished(&self) -> Later {
        // Before anybody sees the output, so that whoever waited for this task finds the place free.
        // Whoever gets the place hears of it only after that, because a waker can block.
        let mut later = Later::default();
        if let Some(limit) = &self.limit {
            later = limit.leave(self);
        }
        if self.seated {
            later = later.and(self.home.leave_seat());
        }
        self.unlist();
        later
    }
}

impl Header {
    /// The task leaves the list of its worker, now or with the next use of the lock. This runs no code of
    /// a user, because the output is not there yet: a ring wakes a thread that shuts the runtime down.
    fn unlist(&self) {
        let place = self.slot.load(Relaxed);
        if place == UNLISTED {
            return;
        }
        if self.pinned {
            // Only its worker runs and destroys a pinned task.
            let current = current().expect("a pinned task ended elsewhere");
            let reference = current.pinned_live.borrow_mut().remove(place);
            current.pinned_count.set(current.pinned_count.get() - 1);
            drop(reference);
            return;
        }
        if let Some(current) = current() {
            if Arc::ptr_eq(&current.home, &self.home) {
                let Some(before) = current.ended.replace(Some(place)) else {
                    return;
                };
                drop(self.home.forget(before));
                return;
            }
        }
        drop(self.home.forget(place));
    }
}

impl Home {
    /// Take the place of one task without waiting. True without a limit as well.
    #[inline]
    fn take_seat(&self) -> bool {
        let seats = self.shared.seats.as_ref();
        seats.is_none_or(|seats| seats.try_take_at(self.worker))
    }

    #[inline]
    pub(crate) fn leave_seat(&self) -> Later {
        let seats = self.shared.seats.as_ref();
        seats.map_or_else(Later::default, |seats| seats.give_back_at(self.worker))
    }

    /// Take a task off the list. The caller drops the result without a lock.
    fn forget(&self, place: u32) -> Option<Reference<Header>> {
        let worker = &self.shared.workers[self.worker];
        let forgotten = worker.lock().queue.forget(Some(place));
        let (reference, toll) = forgotten?;
        self.shared.bell.ring(toll);
        reference
    }
}

/// A worker between the steps in `duty`.
struct Asleep<'a> {
    shared: &'a Shared,
    current: &'a Current,
    own: &'a mut Own,
}

impl Sleeper for Asleep<'_> {
    fn ends(&mut self) -> bool {
        match self.shared.phase.now() {
            Stage::Open => false,
            // It has to do W1 first. Then it can sleep like before.
            Stage::Refusing => self.current.may_tell(),
            Stage::Ending => true,
        }
    }

    fn has_work(&mut self, _: &mut Me) -> bool {
        #[cfg(ritsu_model = "shuttle")]
        self.shared.pause(Cut::Parking);
        self.shared.has_work(self.own.me)
    }

    fn waits_at(&mut self, _: &mut Me, peer: usize) -> bool {
        let shared = self.shared;
        shared.workers[peer].lock().has_offer(&shared.driver.duty)
    }
    fn wait(&mut self, _: &mut Me) {
        let me = self.own.me;
        self.shared.driver.wait(
            me,
            &mut self.own.scratch,
            self.shared.phase.now() != Stage::Open,
            || self.shared.workers[me].queued.load(Relaxed) != 0,
        );
    }
    fn awake(&mut self) {
        self.shared.driver.awake();
        self.shared.measure();
    }
}

impl Shared {
    #[cfg(ritsu_model = "shuttle")]
    fn pause(&self, at: Cut) {
        let gate = self.cut.lock().unwrap().take_if(|(cut, _)| *cut == at);
        if let Some((_, gate)) = gate {
            gate.wait();
            gate.wait();
        }
    }

    fn schedule(&self, task: Runnable<Header>) {
        #[cfg(feature = "metric-times")]
        task.header().stamp.publish();
        self.probe.gained();
        let current = current().filter(|current| std::ptr::eq(&*current.home.shared, self));
        let here = current.as_ref().map(|current| current.home.worker);
        if task.header().pinned {
            let home = task.header().home.worker;
            if let Some(current) = current.filter(|_| here == Some(home)) {
                current.push_pinned(task);
                return;
            }
            if self.give(home, task).is_err() {
                // The worker keeps running while a pinned task is alive.
                unreachable!("a pinned task has lost its worker");
            }
            return;
        }
        let Some(current) = current else {
            return self.distribute(task);
        };
        let here = current.home.worker;
        let mut locked = self.workers[here].lock();
        if locked.queue.closed {
            drop(locked);
            return self.distribute(task);
        }
        // Equivalent to an uncontested push/pop. A prior pinned or movable
        // entry, including a remote insertion during park, always goes first.
        if current.selecting.get()
            && locked.queue.len() == 0
            && current.pinned.borrow().is_empty()
            && self.phase.now() == Stage::Open
        {
            locked.queue.pinned_next = !locked.queue.pinned_next;
            count(Count::Direct, 1);
            current.selected.set(Some(task));
            return;
        }
        locked.push_woken(task).by_itself();
        let pile = locked.pile();
        drop(locked);
        self.driver.cover();
        self.offer(pile);
    }

    /// Give a task from outside to the workers in turn.
    fn distribute(&self, mut task: Runnable<Header>) {
        let count = self.workers.len();
        let start = self.turn.fetch_add(1, Relaxed);
        for offset in 0..count {
            match self.give(start.wrapping_add(offset) % count, task) {
                Ok(()) => return,
                Err(back) => task = back,
            }
        }
        // All workers have ended. This thread holds the right and destroys the future.
        drop(task);
    }

    /// Queue a task at a worker that is not the current one.
    fn give(&self, worker: usize, task: Runnable<Header>) -> Result<(), Runnable<Header>> {
        let mut locked = self.workers[worker].lock();
        if locked.queue.closed {
            return Err(task);
        }
        let queued = locked.push(task);
        let movable = locked.queue.movable();
        drop(locked);
        if movable != 0 {
            self.driver.cover();
        }
        self.tell(queued, worker, movable);
        Ok(())
    }

    /// How far the queues are apart. Only for builds that count.
    fn measure(&self) {
        #[cfg(feature = "counters")]
        {
            let length =
                |worker: &Worker| worker.queued.load(Relaxed) + worker.pinned.load(Relaxed);
            count(Count::Batches, 1);
            count(
                Count::Shortest,
                self.workers.iter().map(length).min().unwrap_or(0),
            );
            count(
                Count::Longest,
                self.workers.iter().map(length).max().unwrap_or(0),
            );
        }
    }

    /// Another thread has queued a task at this worker, which has so many movable ones now.
    fn tell(&self, queued: Queued, worker: usize, movable: usize) {
        let pile = match self.driver.duty.tell(queued) {
            Ok(call) => {
                self.driver.wake(call);
                Pile::grown(worker, movable)
            }
            // The worker is busy, and nobody knows for how long.
            Err(_) => Pile::behind(worker, movable),
        };
        self.offer(pile);
    }

    /// Show spare work to others. Then wake one sleeper to look for it, unless one is looking
    /// already.
    fn offer(&self, pile: Pile) {
        let mut need: Option<Attend> = self.driver.duty.offer(pile);
        if need.is_some() {
            if let Some(call) = self.driver.duty.call(&mut need) {
                count(Count::Calls, 1);
                self.driver.wake(call);
            }
        }
    }

    /// Take half of the movable tasks of another worker, or its only one.
    fn steal(&self, thief: usize, victim: usize) -> usize {
        let mut locked = self.workers[victim].lock();
        if !locked.has_offer(&self.driver.duty) {
            return 0;
        }
        let taken = locked.queue.take_half(self.haul);
        // The last one ends the offer.
        locked.has_offer(&self.driver.duty);
        drop(locked);
        let moved = taken.len();
        count(Count::Moves, moved);
        count(Count::QueueEntries, moved);
        let mut own = self.workers[thief].lock();
        // Only a worker that still runs steals, so the queue is open.
        own.extend(taken).by_itself();
        let pile = own.pile();
        drop(own);
        self.driver.cover();
        self.offer(pile);
        moved
    }

    /// Look for spare work. Reads one word if there is none.
    fn search(&self, place: &mut Me, _after_poll: bool) -> bool {
        let me = place.worker();
        let offers = self.driver.duty.offers(place);
        // Begin behind the own number, so that not everybody goes to the first queue.
        let later = offers & (u64::MAX << me);
        [later, offers & !later].into_iter().any(|mut offers| {
            while offers != 0 {
                let peer = offers.trailing_zeros() as usize;
                offers &= offers - 1;
                let moved = self.steal(me, peer);
                #[cfg(feature = "counters")]
                crate::metrics::search(_after_poll, moved);
                if moved != 0 {
                    return true;
                }
            }
            false
        })
    }

    fn has_work(&self, me: usize) -> bool {
        let worker = &self.workers[me];
        // Events end a sleep anyway, so the first part is a second safeguard.
        if worker.pinned.load(Relaxed) > 0 {
            return true;
        }
        let mut locked = worker.lock();
        // Its own offer ends here, so that others do not look in vain.
        locked.has_offer(&self.driver.duty) || locked.queue.len() > 0
    }

    /// One worker, until the runtime closes.
    fn work(&self, current: &Current, own: &mut Own, place: &mut Me) {
        let me = own.me;
        let worker = &self.workers[me];
        let mut again = None;
        let mut pinned_turn = false;
        let mut after_poll = false;
        let mut turn = 0u32;
        let (mut turns, mut looked) = (0, sys::time::now());
        loop {
            turn = turn.wrapping_add(1);
            worker.turns.store(turn, Relaxed);
            turns += 1;
            let mut help = self.driver.help(me);
            while help != 0 {
                let peer = help.trailing_zeros() as usize;
                #[cfg(feature = "counters")]
                let resumed =
                    self.driver.requested_turn(peer) != self.workers[peer].turns.load(Relaxed);
                let _moved = self.steal(me, peer);
                #[cfg(feature = "counters")]
                crate::metrics::help(_moved, resumed);
                help &= help - 1;
            }
            if self.driver.used(me) {
                let now = sys::time::now();
                if turns >= LOOK_AT_EVENTS || now.duration_since(looked) >= LOOK_AFTER {
                    (turns, looked) = (0, now);
                    if self.driver.look(me, &mut own.scratch) {
                        self.driver.duty.found(place);
                        // A waker can be code of the program and block. So nothing that others could
                        // run may be in the hand of this worker when it calls one.
                        let holds = again
                            .as_ref()
                            .is_some_and(|task: &Runnable<Header>| !task.header().pinned);
                        if holds {
                            let mut locked = worker.lock();
                            if let Some(task) = again.take() {
                                locked.push(task).by_itself();
                            }
                            let left = locked.queue.movable();
                            drop(locked);
                            self.driver.cover();
                            self.offer(Pile::behind(me, left));
                        }
                        self.measure();
                        self.driver.deliver(me, false);
                    }
                }
            }
            if let Some(task) = again.take_if(|task: &mut Runnable<Header>| task.header().pinned) {
                current.push_pinned(task);
            }
            // Pinned tasks of this worker and all others in turn. The former need no lock.
            let mut next = None;
            if pinned_turn || worker.queued.load(Relaxed) == 0 {
                next = current.pop_pinned();
            }
            pinned_turn = next.is_none();
            let mut left = worker.movable.load(Relaxed);
            if next.is_none() || again.is_some() {
                let mut locked = worker.lock();
                let forgotten = locked.queue.forget(current.ended.take());
                let requeued = again.is_some();
                if let Some(task) = again.take() {
                    locked.push(task).by_itself();
                }
                if next.is_none() {
                    next = locked.queue.pop();
                }
                left = locked.queue.movable();
                drop(locked);
                if requeued && left != 0 {
                    self.driver.cover();
                }
                self.forgotten(forgotten);
            }
            if next.is_none() {
                next = current.pop_pinned();
            }
            // Not before the look, which runs wakers. One that blocks can end after a shutdown has
            // given this worker up, and then nothing may be polled any more.
            if !self.phase.seems_open() && self.has_to_end(current) {
                again = next;
                break;
            }
            let task = if let Some(task) = next {
                task
            } else {
                if self.search(place, std::mem::take(&mut after_poll)) {
                    continue;
                }
                let mut sleeper = Asleep {
                    shared: self,
                    current,
                    own,
                };
                self.driver.duty.sleep(place, &mut sleeper, false);
                (turns, looked) = (0, sys::time::now());
                let Some(waker) = self.driver.deliver(me, !cfg!(feature = "wake-slot")) else {
                    continue;
                };
                // Only our own consuming Wake can run here. Never call another
                // callback, even a destructor, with a selected runnable.
                #[cfg(ritsu_model = "shuttle")]
                self.pause(Cut::Delivering);
                current.selecting.set(true);
                waker.wake();
                current.selecting.set(false);
                let Some(task) = current.selected.take() else {
                    continue;
                };
                #[cfg(ritsu_model = "shuttle")]
                self.pause(Cut::Selected);
                if self.phase.now() == Stage::Ending {
                    again = Some(task);
                    break;
                }
                turn = turn.wrapping_add(1);
                worker.turns.store(turn, Relaxed);
                turns = 1;
                left = 0;
                task
            };
            after_poll = true;
            self.driver.duty.found(place);
            // What is left waits behind this turn.
            self.offer(Pile::behind(me, left));
            // Nothing polls around a turn, and the next one sets this again.
            budget::reset();
            // The closure alone would cost instructions in every turn.
            #[cfg(feature = "test-clock")]
            {
                again = self.probe.turn(|| run(current, task));
            }
            #[cfg(not(feature = "test-clock"))]
            {
                again = run(current, task);
            }
            #[cfg(feature = "metric-times")]
            if let Some(task) = &again {
                task.header().stamp.publish();
            }
        }
        // A destructor polls as well, and the last turn may have used up its units.
        budget::reset();
        drop(again);
    }

    /// End a worker. Its tasks are destroyed, here or by whoever runs them. It stays
    /// until its queue is empty and no pinned task is left, because nobody else may
    /// destroy those. From then on others refuse to queue anything here.
    fn retire(&self, current: &Current, own: &mut Own, place: &mut Me) {
        let me = own.me;
        let worker = &self.workers[me];
        self.driver.duty.found(place);
        // E3. Nothing gets into the list after this.
        let (toll, mut portion) = {
            let roll = &mut worker.lock().queue.roll;
            (roll.end(), roll.portion(None, PORTION))
        };
        self.bell.ring(toll);
        // In portions, because others need the lock to end their tasks.
        while let Some(&(last, _)) = portion.last() {
            let more = portion.len() == PORTION;
            portion.into_iter().for_each(|(_, task)| task.abort());
            if !more {
                break;
            }
            portion = worker.lock().queue.roll.portion(Some(last), PORTION);
        }
        let live: Vec<_> = current.pinned_live.borrow().iter().cloned().collect();
        live.into_iter().for_each(Reference::abort);
        loop {
            worker
                .turns
                .store(worker.turns.load(Relaxed).wrapping_add(1), Relaxed);
            let mut locked = worker.lock();
            let forgotten = locked.queue.forget(current.ended.take());
            let next = current.pop_pinned().or_else(|| locked.queue.pop());
            let done = next.is_none() && current.pinned_count.get() == 0;
            locked.queue.closed = done;
            // W1, if somebody cancels the tasks while another thread still waits for them.
            let toll = done.then(|| locked.queue.roll.tell_pinned_gone());
            drop(locked);
            self.forgotten(forgotten);
            toll.into_iter().for_each(|toll| self.bell.ring(toll));
            match next {
                // Every task was aborted. One from another worker may still be polled.
                Some(task) => {
                    budget::reset();
                    drop(task);
                }
                None if done => break,
                None => {
                    let mut sleeper = Asleep {
                        shared: self,
                        current,
                        own,
                    };
                    self.driver.duty.sleep(place, &mut sleeper, true);
                    self.driver.deliver(me, false);
                }
            }
        }
        // A caller that waits for this worker also joins it. So it counts only when nothing of a user
        // is left to run.
        self.exits.leave(me, self.workers.len(), || {
            self.exits.announce(self.driver.close());
        });
    }

    /// F2, after the lock.
    #[inline]
    fn forgotten(&self, forgotten: Forgotten) {
        if let Some((reference, toll)) = forgotten {
            self.bell.ring(toll);
            drop(reference);
        }
    }

    /// The runtime ends. W1, or true if this worker has to stop. Not inline, because with this in
    /// the loop each turn took 35 instructions more.
    #[cold]
    #[inline(never)]
    fn has_to_end(&self, current: &Current) -> bool {
        let ends = self.phase.now() == Stage::Ending;
        if !ends {
            self.tell_pinned_gone(current);
        }
        ends
    }

    /// W1. This worker has seen the refusal, so its next pinned spawn sees it as well.
    fn tell_pinned_gone(&self, current: &Current) {
        if current.may_tell() {
            current.told.set(true);
            let worker = &self.workers[current.home.worker];
            let toll = worker.lock().queue.roll.tell_pinned_gone();
            self.bell.ring(toll);
        }
    }

    /// R1 to R3: accept no task any more. Those that are there go on. Can be repeated, and whoever
    /// ends the runtime does all of it.
    fn refuse(&self) {
        // R1
        self.phase.raise(Stage::Refusing);
        // R2
        closing::refuse(self, &self.bell);
        // R3. Whoever waits for a place gets an error.
        if let Some(seats) = &self.seats {
            self.exits.announce(seats.close());
        }
    }

    /// D: wait until all tasks are done, up to this moment.
    fn drain(&self, deadline: Option<Instant>) {
        self.refuse();
        // R4. Each worker has to do W1.
        self.unpark_all();
        closing::wait(self, &self.bell, deadline);
    }

    fn close(&self) {
        // E1. A task that is cancelled gives its place back, and nobody may get that.
        self.refuse();
        // E2
        self.phase.raise(Stage::Ending);
        self.unpark_all();
    }

    fn unpark_all(&self) {
        for worker in 0..self.workers.len() {
            self.driver.unpark(worker);
        }
    }
}

impl Rolls for Shared {
    type Member = Reference<Header>;
    fn count(&self) -> usize {
        self.workers.len()
    }
    fn with<R>(&self, at: usize, use_it: impl FnOnce(&mut Roll<Self::Member>) -> R) -> R {
        use_it(&mut self.workers[at].lock().queue.roll)
    }
}

/// Starts tasks on a runtime from anywhere.
#[derive(Clone)]
pub struct Spawner(Homes);

impl Spawner {
    /// The runtime of the current worker.
    pub fn current() -> Option<Self> {
        current().map(|current| Self(current.homes.clone()))
    }

    #[cfg(ritsu_model = "shuttle")]
    pub fn pause_once(&self, at: Cut) -> Arc<shuttle::sync::Barrier> {
        let gate = Arc::new(shuttle::sync::Barrier::new(2));
        *self.shared().cut.lock().unwrap() = Some((at, gate.clone()));
        gate
    }

    fn shared(&self) -> &Shared {
        &self.0[0].shared
    }

    /// The words of the scheduler, for a test that got stuck.
    #[cfg(ritsu_model)]
    pub fn state(&self) -> String {
        let shared = self.shared();
        let mut text = shared.driver.duty.describe();
        for (number, worker) in shared.workers.iter().enumerate() {
            text += &format!(
                "\n  {number}: queued {:?} turns {:?} token {}",
                worker.queued,
                worker.turns,
                shared.driver.describe(number)
            );
        }
        text
    }

    /// Cancel all tasks and end the workers without waiting for them.
    pub fn close(&self) {
        self.shared().close();
    }

    /// Start a task. On a worker of this runtime it stays there until that is busy with
    /// something else.
    ///
    /// Once a shutdown has begun, it never starts and ends with [`JoinError::Closed`].
    /// If its scope or the runtime is full, it never starts and ends with [`JoinError::Full`].
    pub fn spawn<F>(&self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        // Also from a task of another runtime, or it could leave its scope that way.
        let current = current();
        let limit = limit_of(current.as_deref());
        if let Some(refusal) = limit.as_ref().and_then(|limit| limit.refuses()) {
            return Handle::refused(refusal);
        }
        let (home, here) = self.home_near(current.as_deref());
        match self.admit(home, limit.as_deref()) {
            Ok(seated) => self.start(future, home, here, limit, seated, Kind::Task),
            Err(refusal) => Handle::refused(refusal),
        }
    }

    /// Start a task that belongs to no scope and needs no place in the runtime. For work of the
    /// runtime itself that has to be done.
    pub(crate) fn spawn_free<F>(&self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let current = current();
        let (home, here) = self.home_near(current.as_deref());
        self.start(future, home, here, None, false, Kind::Sweep)
    }

    #[cfg(feature = "test-clock")]
    pub(crate) fn probe(&self) -> &Probe {
        &self.shared().probe
    }

    /// Its workers are gone, and its timers were all woken.
    pub(crate) fn has_ended(&self) -> bool {
        self.shared().driver.is_closed()
    }

    /// Wake after this time, from a worker of this runtime.
    pub(crate) fn alarm(&self, after: Duration, waker: Waker) -> Alarm {
        let current = current();
        let here = current.filter(|current| std::ptr::eq(&*current.home.shared, self.shared()));
        let worker = here.map(|current| current.home.worker);
        self.shared()
            .driver
            .alarm(worker, sys::time::now() + after, waker)
    }

    pub(crate) fn cancel_alarm(&self, alarm: Alarm) {
        self.shared().driver.cancel(alarm);
    }

    fn next_home(&self) -> &Arc<Home> {
        let next = self.shared().turn.fetch_add(1, Relaxed) % self.0.len();
        &self.0[next]
    }

    /// Start a task whose place in its scope is already taken. If the runtime is full or refuses, the
    /// place goes back and the future too. If a shutdown begins just now, then the future is dropped and the
    /// handle says so.
    pub(crate) fn spawn_charged<F>(
        &self,
        future: F,
        limit: std::sync::Arc<Limit>,
    ) -> Result<Handle<F::Output>, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let current = current();
        let (home, here) = self.home_near(current.as_deref());
        match self.admit(home, Some(&limit)) {
            Ok(seated) if self.is_open() => {
                Ok(self.start(future, home, here, Some(limit), seated, Kind::Task))
            }
            Ok(seated) => {
                let mut later = limit.give_back();
                if seated {
                    later = later.and(home.leave_seat());
                }
                later.run();
                Err(future)
            }
            Err(_) => Err(future),
        }
    }

    /// Start a task whose places in its scope and in the runtime are taken.
    pub(crate) fn spawn_seated<F>(
        &self,
        future: F,
        limit: Option<std::sync::Arc<Limit>>,
        seat: Seat,
    ) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let current = current();
        let (home, here) = self.home_near(current.as_deref());
        // From here on the task has it.
        seat.keep();
        self.start(future, home, here, limit, true, Kind::Task)
    }

    /// Wait for the place of one task in the runtime.
    pub(crate) async fn seat(&self) -> Result<Seat, NoRoom> {
        if let Some(seats) = &self.shared().seats {
            seats.take(1).await?;
        }
        Ok(self.taken_seat())
    }

    /// The same without waiting.
    pub(crate) fn try_seat(&self) -> Option<Seat> {
        let current = current();
        let (home, _) = self.home_near(current.as_deref());
        home.take_seat().then(|| self.taken_seat())
    }

    /// The same in the hands of the caller, who gets a [`Self::taken_seat`] at the end. None without a
    /// limit.
    pub(crate) fn wait_for_seat(&self) -> Option<Take> {
        let seats = self.shared().seats.as_ref();
        seats.map(|seats| seats.take(1))
    }

    /// Whoever waited for something of this runtime or of a scope that ends with it.
    pub(crate) fn announce(&self, later: Later) {
        self.shared().exits.announce(later);
    }

    pub(crate) fn taken_seat(&self) -> Seat {
        Seat(Some(self.clone()))
    }

    /// This worker, if it is one of this runtime, and whether it is.
    fn home_near<'a>(&'a self, current: Option<&'a Current>) -> (&'a Arc<Home>, bool) {
        let here = current.filter(|current| std::ptr::eq(&*current.home.shared, self.shared()));
        let home = here.map_or_else(|| self.next_home(), |current| &current.home);
        (home, here.is_some())
    }

    /// Whether a task may start there. True if it has a place in the runtime, and false if there is no
    /// limit. If not, this gives the place in the scope back.
    #[inline]
    fn admit(&self, home: &Home, limit: Option<&Limit>) -> Result<bool, JoinError> {
        if self.shared().seats.is_none() {
            return Ok(false);
        }
        if home.take_seat() {
            return Ok(true);
        }
        Err(self.no_seat(limit))
    }

    #[cold]
    #[inline(never)]
    fn no_seat(&self, limit: Option<&Limit>) -> JoinError {
        if let Some(limit) = limit {
            limit.give_back().run();
        }
        if self.is_open() {
            JoinError::Full
        } else {
            JoinError::Closed
        }
    }

    /// Whether no shutdown has begun.
    pub(crate) fn is_open(&self) -> bool {
        self.shared().phase.now() == Stage::Open
    }

    fn start<F>(
        &self,
        future: F,
        home: &Arc<Home>,
        here: bool,
        limit: Option<std::sync::Arc<Limit>>,
        seated: bool,
        kind: Kind,
    ) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let shared = self.shared();
        let header = Header {
            #[cfg(feature = "counters")]
            stamp: Default::default(),
            home: home.clone(),
            slot: AtomicU32::new(UNLISTED),
            pinned: false,
            seated,
            limit,
        };
        let (task, handle) = task::new(future, header);
        if is_too_late(&task) {
            drop(task);
            return handle;
        }
        let reference = task.reference();
        let worker = &shared.workers[home.worker];
        let mut locked = worker.lock();
        let slot = match locked.queue.roll.admit(reference, kind) {
            Ok(slot) => slot,
            Err(reference) => {
                drop(locked);
                drop((reference, task));
                return handle;
            }
        };
        task.header().slot.store(slot, Relaxed);
        shared.probe.gained();
        #[cfg(feature = "metric-times")]
        task.header().stamp.publish();
        let queued = locked.push(task);
        let (pile, movable) = (locked.pile(), locked.queue.movable());
        drop(locked);
        shared.driver.cover();
        if here {
            queued.by_itself();
            shared.offer(pile);
        } else {
            shared.tell(queued, home.worker, movable);
        }
        handle
    }
}

/// The place of one task in a runtime. Dropping it gives the place back.
pub(crate) struct Seat(Option<Spawner>);
impl Seat {
    fn keep(mut self) {
        self.0 = None;
    }

    /// As a drop. The result tells who gets it.
    pub(crate) fn give_back(mut self) -> Later {
        self.leave()
    }

    fn leave(&mut self) -> Later {
        let spawner = self.0.take();
        spawner.map_or_else(Later::default, |spawner| spawner.0[0].leave_seat())
    }
}
impl Drop for Seat {
    fn drop(&mut self) {
        self.leave().run();
    }
}

/// Before anybody can run it, or the end of the scope could miss it.
fn is_too_late(task: &Runnable<Header>) -> bool {
    let limit = task.header().limit.as_ref();
    limit.is_some_and(|limit| !limit.enter(task))
}

/// Start a pinned task on the current worker.
pub(crate) fn start_pinned<F>(future: F) -> Handle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let current = current().expect("spawn_local needs a worker");
    // Read on the worker that does W1. So after that this is not open.
    if !current.home.shared.phase.seems_open() {
        return Handle::refused(JoinError::Closed);
    }
    let limit = current.limit.borrow().clone();
    if let Some(refusal) = limit.as_ref().and_then(|limit| limit.refuses()) {
        return Handle::refused(refusal);
    }
    let header = Header {
        #[cfg(feature = "counters")]
        stamp: Default::default(),
        home: current.home.clone(),
        slot: AtomicU32::new(UNLISTED),
        pinned: true,
        seated: false,
        limit,
    };
    let (task, handle) = task::new(future, header);
    if is_too_late(&task) {
        drop(task);
        return handle;
    }
    current.list_pinned(&task);
    current.home.shared.probe.gained();
    #[cfg(feature = "metric-times")]
    task.header().stamp.publish();
    current.push_pinned(task);
    handle
}

/// Threads that did not end in time. Helper indices follow the workers.
#[derive(Debug, PartialEq, Eq)]
pub struct Stuck {
    /// Their numbers.
    pub workers: Vec<usize>,
    /// For each of them the innermost future that it polls or destroys and that was wrapped with
    /// `ritsu::diagnostics::instrument`.
    #[cfg(feature = "diagnostics")]
    pub task_names: Vec<Option<&'static str>>,
}

impl Stuck {
    fn new(workers: Vec<usize>, _shared: &Shared) -> Self {
        Self {
            #[cfg(feature = "diagnostics")]
            task_names: workers
                .iter()
                .map(|&at| {
                    if at < _shared.workers.len() {
                        _shared.probe.name(at)
                    } else {
                        None
                    }
                })
                .collect(),
            workers,
        }
    }
}

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("still running:")?;
        #[cfg(feature = "diagnostics")]
        let mut names = self.task_names.iter();
        for worker in &self.workers {
            write!(f, " worker {worker}")?;
            #[cfg(feature = "diagnostics")]
            if let Some(Some(name)) = names.next() {
                write!(f, " in {name:?}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for Stuck {}

#[inline(always)]
fn run(current: &Current, task: Runnable<Header>) -> Option<Runnable<Header>> {
    if task.header().limit.is_some() {
        run_limited(current, task)
    } else {
        task.run()
    }
}

/// The children of this task belong to its scope.
fn run_limited(current: &Current, task: Runnable<Header>) -> Option<Runnable<Header>> {
    *current.limit.borrow_mut() = task.header().limit.clone();
    let again = task.run();
    let limit = current.limit.borrow_mut().take();
    drop(limit);
    again
}

/// How to build a [`Runtime`].
pub struct Builder {
    workers: usize,
    watch: Option<Duration>,
    haul: usize,
    batch: usize,
    limit: Option<usize>,
    name: String,
}

impl Builder {
    /// A runtime with 1 to 64 workers, plus a lookout and two callback threads
    /// unless watching is disabled. See [`Builder::build`].
    pub fn new(workers: usize) -> Self {
        Self {
            workers,
            watch: WATCH,
            haul: HAUL,
            batch: BATCH,
            limit: None,
            name: "ritsu-proto".into(),
        }
    }

    /// The beginning of the names of the threads. The first worker of the default is
    /// "ritsu-proto-0".
    pub fn thread_name(mut self, prefix: impl Into<String>) -> Self {
        self.name = prefix.into();
        self
    }

    /// How often the lookout samples workers. Tests use None, so that it
    /// cannot hide a lost wake.
    pub fn watch(mut self, every: Option<Duration>) -> Self {
        self.watch = every;
        self
    }

    /// The most tasks that move at once and the most events of one look at the kernel. For
    /// experiments.
    pub fn sizes(mut self, tasks: usize, events: usize) -> Self {
        assert!(tasks > 0 && events > 0);
        (self.haul, self.batch) = (tasks, events);
        self
    }

    /// The most tasks at a time, from the spawn until the future is destroyed. None by default
    /// in this prototype. A [local](crate::local) task does not count, and neither does the future of a
    /// `block_on`.
    ///
    /// A spawn on a full runtime fails with [`JoinError::Full`], and [`Spawner::spawn_wait`] waits.
    /// **If all tasks wait there, none can go on**, because each keeps its own place. So
    /// leave room for as many children as may start at once.
    pub fn limit(mut self, tasks: usize) -> Self {
        self.limit = Some(tasks);
        self
    }

    /// Start the threads.
    ///
    /// # Errors
    /// InvalidInput for no worker or more than 64, for a limit of 0 and for a name with a NUL byte.
    /// The error of the system if it gives no thread or no event queue. Threads that already run end
    /// first.
    pub fn build(self) -> io::Result<Runtime> {
        let problem = if !(1..=MOST_WORKERS).contains(&self.workers) {
            Some("a runtime has 1 to 64 workers")
        } else if self.limit == Some(0) {
            Some("a limit of no tasks")
        } else if self.name.contains('\0') {
            Some("the name of a thread contains a NUL byte")
        } else {
            None
        };
        if let Some(problem) = problem {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, problem));
        }
        let (duty, places) = Duty::new(self.workers);
        let shared = Arc::new(Shared {
            #[cfg(ritsu_model = "shuttle")]
            cut: Default::default(),
            workers: (0..self.workers).map(Worker::new).collect(),
            driver: Driver::new(self.workers, duty, self.watch.unwrap_or_default())?,
            turn: AtomicUsize::new(0),
            phase: Phase::default(),
            bell: Bell::default(),
            helpers: Exits::default(),
            haul: self.haul,
            batch: self.batch,
            exits: std::sync::Arc::default(),
            probe: Probe::new(self.workers),
            seats: self
                .limit
                .map(|most| std::sync::Arc::new(Room::with_stock(most, self.workers))),
        });
        let homes: Vec<_> = (0..self.workers)
            .map(|worker| {
                Arc::new(Home {
                    worker,
                    shared: shared.clone(),
                })
            })
            .collect();
        let homes: Homes = homes.into();
        let mut runtime = Runtime {
            spawner: Spawner(homes.clone()),
            threads: Vec::new(),
        };
        for (home, me) in homes.iter().zip(places) {
            // Each worker has a list of its own, which begins with its own home. `Spawner::current`
            // counts a reference to it for each spawn, and with one list for all of them four
            // workers together spawned no more than one. See docs/multicore.md.
            let (before, from) = homes.split_at(home.worker);
            let own: Homes = from.iter().chain(before).cloned().collect();
            let current = (home.clone(), own, me);
            let name = format!("{}-{}", self.name, home.worker);
            let thread = sys::thread::Builder::new()
                .name(name)
                .spawn(move || run_worker(current.0, current.1, current.2));
            // An error drops the runtime, which ends the threads before this one.
            runtime.threads.push(Some(thread?));
        }
        if self.watch.is_some() {
            for offset in 0..3 {
                let shared = shared.clone();
                let index = self.workers + offset;
                let name = format!("{}-helper-{offset}", self.name);
                let thread = sys::thread::Builder::new().name(name).spawn(move || {
                    if offset == 0 {
                        shared.driver.watch(shared.batch, |i| {
                            let worker = &shared.workers[i];
                            (worker.turns.load(Relaxed), worker.movable.load(SeqCst) != 0)
                        });
                    } else {
                        shared.driver.caller();
                    }
                    shared.helpers.leave(index, 3, || {});
                })?;
                runtime.threads.push(Some(thread));
            }
        }
        Ok(runtime)
    }
}

fn run_worker(home: Arc<Home>, homes: Homes, mut me: Me) {
    /// Without its worker a pinned task could never be destroyed.
    struct Fatal;
    impl Drop for Fatal {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("ritsu: a worker failed");
                std::process::abort();
            }
        }
    }
    let _fatal = Fatal;
    #[cfg(feature = "counters")]
    let _metrics = crate::metrics::register(me.worker());
    let current = Rc::new(Current {
        pinned: RefCell::default(),
        pinned_live: RefCell::default(),
        pinned_count: Cell::new(0),
        told: Cell::new(false),
        home,
        homes,
        ended: Cell::new(None),
        original: RefCell::default(),
        selecting: Cell::default(),
        selected: Cell::default(),
        limit: RefCell::new(None),
    });
    CURRENT.with(|slot| *slot.borrow_mut() = Some(current.clone()));
    let shared = current.home.shared.clone();
    shared.probe.enter(me.worker());
    let mut own = Own {
        me: me.worker(),
        scratch: Scratch::new(shared.batch),
    };
    shared.work(&current, &mut own, &mut me);
    shared.retire(&current, &mut own, &mut me);
    // From here on this thread counts as outside.
    CURRENT.with(|slot| slot.borrow_mut().take());
}

/// The threads of a runtime. Dropping it cancels all tasks and waits for the workers.
pub struct Runtime {
    spawner: Spawner,
    threads: Vec<Option<sys::thread::JoinHandle<()>>>,
}

impl Runtime {
    /// Start tasks from other threads.
    pub fn spawner(&self) -> Spawner {
        self.spawner.clone()
    }

    /// See [`Spawner::spawn`].
    pub fn spawn<F>(&self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn(future)
    }

    /// Run a future on this thread until it is ready. The tasks it spawns run on the
    /// workers.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        enter(Some(self.spawner.0.clone()), future)
    }

    /// Refuse new tasks, cancel all others and wait for the workers for at most this time.
    ///
    /// A worker cannot be stopped inside a poll or a destructor. If one is still there at the end of
    /// the time, it is reported and its thread is left alone. When that call returns, the
    /// worker begins no other poll, destroys what it has and ends. Until then the tasks in its
    /// queue stay, and their handles wait.
    ///
    /// After the last worker leaves, a blocked delivery helper is also reported,
    /// with an index after the workers. The lookout has the first such index.
    /// Ok says that all workers have left the runtime and all tasks are gone. This also waits for two
    /// things that can block, but not longer than `limit`, and it is no error if one is left:
    ///
    /// - Whoever waited for a place, a timer or a socket of the runtime is told, by another thread. It calls
    ///   one waker after another, so one that blocks for good keeps the news from those behind it.
    /// - The threads of the workers end. Then the destructors of their thread-local values run.
    ///
    /// On a worker of this runtime this neither waits for that worker nor reports it. It ends after
    /// the present poll.
    pub fn shutdown(mut self, limit: Duration) -> Result<(), Stuck> {
        // Before anything else, because the first steps call wakers.
        let deadline = deadline(limit);
        self.spawner.shared().close();
        self.finish(deadline)
    }

    /// Refuse new tasks, cancel all others and wait for nothing. The workers end by themselves, as
    /// one that [`Self::shutdown`] has left alone. For the end of a runtime inside of a task.
    pub fn shutdown_background(mut self) {
        self.spawner.shared().close();
        self.threads.clear();
    }

    /// Refuse new tasks and let those that are there go on for at most `grace`. Then cancel the rest
    /// and wait for the workers for at most `limit`.
    ///
    /// - Everybody is refused, also a task that is still running. Its spawn ends with
    ///   [`JoinError::Closed`], and [`Scope::try_spawn`](crate::scope::Scope::try_spawn) returns the
    ///   future. Whoever waits for a place gets the same error.
    /// - A task that was accepted before runs, also if it has not begun yet. This includes
    ///   [local](crate::local) tasks. The call goes on as soon as all are done.
    /// - A task that never ends takes the whole grace. To ask tasks to end, cancel a
    ///   `CancellationToken` first. A supervisor whose children fail tries to start them again until
    ///   then, so stop it as well.
    /// - The second part and the error are those of [`Self::shutdown`].
    ///
    /// # Panics
    /// On a worker of the same runtime, whose task would wait for itself. Then the runtime ends as if
    /// it was dropped.
    pub fn shutdown_graceful(mut self, grace: Duration, limit: Duration) -> Result<(), Stuck> {
        assert!(
            self.own_worker().is_none(),
            "shutdown_graceful on a worker of the same runtime"
        );
        let end = deadline(grace);
        let shared = self.spawner.shared();
        shared.drain(end);
        let end = deadline(limit);
        shared.close();
        self.finish(end)
    }

    /// The number of the current thread, if it is a worker of this runtime. Also inside of a `block_on`.
    fn own_worker(&self) -> Option<usize> {
        let own = sys::thread::current().id();
        let is_own = |thread: &Option<sys::thread::JoinHandle<()>>| {
            thread.as_ref().is_some_and(|it| it.thread().id() == own)
        };
        self.threads.iter().position(is_own)
    }

    /// E4: wait for all workers except the current thread.
    fn finish(&mut self, deadline: Option<Instant>) -> Result<(), Stuck> {
        let shared = self.spawner.shared();
        let own = self.own_worker();
        let others = (0..self.threads.len()).filter(|&worker| Some(worker) != own);
        let n = shared.workers.len();
        let (workers, helpers): (Vec<_>, Vec<_>) = others.partition(|&i| i < n);
        let mut stuck = shared.exits.workers(&workers, deadline);
        // Helpers stop only after the last worker leaves. A worker dropping
        // its own runtime cannot wait for that point.
        let wait_helpers = stuck.is_empty() && own.is_none_or(|i| i >= n);
        if wait_helpers {
            stuck.extend(shared.helpers.workers(&helpers, deadline));
        }
        let threads = self.threads.drain(..).enumerate();
        let ended = threads.filter(|(one, _)| {
            (*one < n || wait_helpers) && Some(*one) != own && !stuck.contains(one)
        });
        closing::join(ended.filter_map(|(_, thread)| thread).collect(), deadline);
        shared.exits.calls(deadline);
        if stuck.is_empty() {
            Ok(())
        } else {
            Err(Stuck::new(stuck, self.spawner.shared()))
        }
    }
}

/// A limit that is too long for the clock is none.
fn deadline(limit: Duration) -> Option<Instant> {
    Instant::now().checked_add(limit)
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.spawner.shared().close();
            let _ = self.finish(None);
        }
    }
}

struct Signal(Parker);
impl Wake for Signal {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        self.0.unpark();
    }
}

/// Run a future on this thread until it is ready.
///
/// Inside a task this blocks the worker. Meanwhile the thread counts as outside, so
/// that what the future starts goes to all workers in turn, and others take the tasks
/// of the blocked worker. A runtime with a single worker would wait forever for them.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let homes = OUTSIDE.with(|homes| homes.borrow().clone());
    enter(homes, future)
}

fn enter<F: Future>(homes: Option<Homes>, future: F) -> F::Output {
    struct Outside(
        Option<Rc<Current>>,
        Option<Homes>,
        Option<std::sync::Arc<Limit>>,
    );
    impl Drop for Outside {
        fn drop(&mut self) {
            CURRENT.with(|slot| *slot.borrow_mut() = self.0.take());
            OUTSIDE.with(|slot| *slot.borrow_mut() = self.1.take());
            let inner =
                BLOCKED.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), self.2.take()));
            drop(inner);
        }
    }
    let limit = current_limit();
    let current = CURRENT.with(|slot| slot.borrow_mut().take());
    let homes = homes.or_else(|| current.as_ref().map(|current| current.homes.clone()));
    let before = OUTSIDE.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), homes));
    let scope = BLOCKED.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), limit));
    let _outside = Outside(current, before, scope);
    let signal = std::sync::Arc::new(Signal(Parker::default()));
    let waker = Waker::from(signal.clone());
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        // A task around this gets the rest of its own units back.
        if let Poll::Ready(output) = budget::scoped(|| future.as_mut().poll(&mut context)) {
            return output;
        }
        signal.0.park();
    }
}
