//! Workers with a queue each, whose tasks can move.
//!
//! | Rule | Where |
//! | --- | --- |
//! | A worker takes tasks from the front of its own queue, movable and pinned ones in turn | `Queue::pop` |
//! | A wake or spawn on a worker stays there. One from outside goes to the workers in turn | `Shared::schedule` |
//! | With a [`Spread`], the tasks of a batch of events then move to short queues of workers that are awake | `Shared::place` |
//! | Work is spare if two or more movable tasks wait, or one behind a turn that has begun. Only spare work wakes a sleeper | `Pile` |
//! | A worker without work takes half of the movable tasks of another one | `Shared::steal` |
//! | A worker that sleeps or wakes up looks at the others once in a millisecond and takes any waiting task. A busy one, and one that wakes up while the lookout watches, helps a worker that is in the same turn as at the last look | `Shared::patrol` |
//! | No thread holds two queue locks, and none runs code of a user | everywhere |
//!
//! A worker that ends hands everything over first. See `Shared::retire`. The end of the whole runtime
//! has the steps R, W, F, D and E of `docs/task-core-prototype.md`, and the rules are in
//! `closing`.
use crate::{
    base::budget,
    closing::{self, Bell, Exits, Kind, Phase, Roll, Rolls, Stage, Toll},
    driver::{Driver, Scratch},
    duty::{Duty, Note, Sleeper},
    marks::{Attend, Empty, Me, Pile, Queued, RingAt},
    park::Parker,
    place::{Batch, Limits},
    probe::Probe,
    room::{NoRoom, Room, Take},
    scope::Limit,
    slab::Slab,
    sys::{
        self,
        sync::{
            atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
            Arc, Mutex, MutexGuard,
        },
    },
    task::{self, Handle, JoinError, Later, Reference, Retired, Runnable, Schedule},
    time::later,
    timers::Alarm,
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

#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
mod alarm_look;
#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
mod arming;
mod inspect;
#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
mod lookout;
#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
pub(crate) use lookout::Lookout;
mod patrol;
mod queue;
#[cfg(feature = "replacement-candidate")]
mod self_wait;
#[cfg(feature = "replacement-candidate")]
pub(crate) use self_wait::{begin_poll, defer_alarm, deferred_here, delivering};

#[cfg(not(feature = "replacement-candidate"))]
pub(crate) fn begin_poll<H: 'static>(_: &Waker) -> impl Drop {
    let _ = std::marker::PhantomData::<H>;
    struct Untracked;
    impl Drop for Untracked {
        fn drop(&mut self) {}
    }
    Untracked
}
#[cfg(all(test, not(ritsu_model)))]
mod retirement;
pub use crate::group::JoinKey;
pub use inspect::Inventory;

/// The most tasks taken from another worker at once, half of its queue otherwise. Busy workers
/// even out longer queues at their next look, see `level`.
const HAUL: usize = 32;
/// Events taken from the kernel at once.
const BATCH: usize = 128;
/// Tasks that a worker cancels at its end without a pause.
const PORTION: usize = if cfg!(ritsu_model) { 2 } else { 64 };
/// Turns after which a worker without sockets and timers reads the clock.
const READ_CLOCK: u32 = if cfg!(feature = "replacement-candidate") {
    1
} else {
    32
};
/// A busy worker looks for events after this many turns or this time, whichever is
/// first. The time matters for long turns: 64 of 100 µs each would take 6.4 ms.
const LOOK_AT_EVENTS: u32 = 64;
/// One bit for each in a word. `Duty` needs the same.
const MOST_WORKERS: usize = 64;
pub(crate) const LOOK_AFTER: Duration = Duration::from_micros(50);
/// Every worker looks at the others once in this time, also from its sleep.
const WATCH: Duration = Duration::from_millis(1);

fn lookout_watches(watch: Option<Duration>) -> bool {
    cfg!(feature = "adaptive-lookout") && watch == Some(WATCH)
}

/// A worker that leaves the event queue wakes nobody to wait there. It is usually back
/// soon. If more than one task became ready, the spare ones call a sleeper, which ends up
/// in the queue. If the worker stays away, a sleeper whose limit ends takes the role.
const LAZY_ROLE: bool = cfg!(feature = "lazy-role");
/// See `Builder::spread`.
const SPREAD: Spread = if cfg!(feature = "spread-home") {
    Spread::Home
} else if cfg!(feature = "spread-shortest") {
    Spread::Shortest
} else {
    Spread::Own
};
/// How much longer than the shortest queue that of a home may be.
const HOME: Limits = Limits {
    num: 3,
    den: 2,
    slack: 8,
};
/// See `Spread::Surplus`. A smaller part is not worth the lock of another queue.
const SURPLUS: usize = 4;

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
    /// A worker looked at the others because the time had come. Not after a sleep that the lookout
    /// watches, see `Reads`.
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
    #[cfg(all(feature = "runtime-debug", not(ritsu_model)))]
    {
        use crate::debug::locks::{lock, Class};
        let class = match _taken {
            Count::SourceLocks => Class::Registration,
            _ => Class::RunQueue,
        };
        count(_taken, 1);
        lock(mutex, class, cfg!(feature = "counters"), || {
            count(_contended, 1)
        })
    }
    #[cfg(not(all(feature = "runtime-debug", not(ritsu_model))))]
    {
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

/// The place of a task in a list that it may leave now, because it has retired.
struct Left(u32, Retired);

/// What was in the list, and whether a shutdown has to hear of it.
type Forgotten = Option<(Option<Reference<Header>>, Toll)>;

type Queue = queue::Queue<Runnable<Header>, Roll<Reference<Header>>>;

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

pub(crate) struct Shared {
    workers: Box<[Worker]>,
    pub(crate) driver: Arc<Driver>,
    /// Empty in the shared arm; shard zero also holds the scheduler marks.
    shards: Box<[Arc<Driver>]>,
    next_source: AtomicUsize,
    #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
    parks: Box<[std::os::fd::OwnedFd]>,
    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    lookout: Arc<Lookout>,
    /// The next worker for a task from outside.
    turn: AtomicUsize,
    phase: Phase,
    bell: Bell,
    /// A sleeper wakes up now and then to look for stuck workers.
    watch: Option<Duration>,
    #[cfg(all(feature = "one-cpu-yield", target_os = "linux", not(ritsu_model)))]
    yield_for_events: bool,
    /// More workers than CPUs, so a busy worker has to let the one in the event queue run.
    #[cfg(all(
        feature = "replacement-candidate",
        target_os = "linux",
        not(ritsu_model)
    ))]
    crowded: bool,
    haul: usize,
    batch: usize,
    level: bool,
    spread: Spread,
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
    /// The turns of the others at the last look.
    seen: Vec<Option<u32>>,
    /// When to look again.
    patrol: Instant,
    scratch: Scratch,
    stolen: Vec<Runnable<Header>>,
    /// The last sleep has left wakers to call. True if it was one with a wait.
    kept: Option<bool>,
    /// For `place`, empty between two calls: the tasks for each worker, the lengths of the queues, and the turns of the
    /// others at some delivery before.
    groups: Vec<Vec<Runnable<Header>>>,
    lengths: Vec<u32>,
    turns: Vec<u32>,
    turns_read: Instant,
    /// One bit for each worker that was in the same turn for longer than `LOOK_AFTER`.
    stuck: u64,
    /// For the choice of two workers. Any numbers will do.
    dice: u32,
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
    /// While events are delivered: how many movable tasks they have put into the own queue.
    woken: Cell<Option<usize>>,
    #[cfg(feature = "replacement-candidate")]
    turn: self_wait::Turn,
    home: Arc<Home>,
    homes: Homes,
    /// A task of this worker that has ended. Its place in the list is cleared with
    /// the next use of the lock.
    ended: Cell<Option<Left>>,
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

#[cfg(all(test, not(ritsu_model), unix, not(miri)))]
pub(crate) fn queued_on_caller() -> Option<usize> {
    current().map(|c| c.home.shared.workers[c.home.worker].lock().queue.movable())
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
pub(crate) fn nearest() -> io::Result<(Arc<Driver>, Option<usize>)> {
    nearest_for(false)
}

#[cfg(all(unix, not(ritsu_model)))]
pub(crate) fn has_driver() -> bool {
    current().is_some()
        || OUTSIDE
            .try_with(|homes| homes.borrow().is_some())
            .unwrap_or(false)
}

pub(crate) fn nearest_for(socket: bool) -> io::Result<(Arc<Driver>, Option<usize>)> {
    if let Some(current) = current() {
        return Ok(current
            .home
            .shared
            .registration(Some(current.home.worker), socket));
    }
    let homes = OUTSIDE.try_with(|homes| homes.borrow().clone());
    let homes = homes.ok().flatten();
    let homes = homes.ok_or_else(|| io::Error::other("there is no runtime on this thread"))?;
    let shared = &homes[0].shared;
    if !shared.owns_events() {
        shared.turn.fetch_add(1, Relaxed);
    }
    Ok(shared.registration(None, socket))
}

impl Current {
    /// Whether W1 is next, once the runtime refuses.
    fn may_tell(&self) -> bool {
        !self.told.get() && self.pinned_count.get() == 0
    }

    fn list_pinned(&self, task: &Runnable<Header>) {
        let (slot, count) = closing::pin_member(
            &mut self.pinned_live.borrow_mut(),
            self.pinned_count.get(),
            task.reference(),
        );
        self.pinned_count.set(count);
        task.header().slot.store(slot, Relaxed);
    }

    /// The only way down for the count that W1 needs.
    fn unlist_pinned(&self, Left(place, _retired): Left) -> Option<Reference<Header>> {
        let (reference, count) = closing::unpin_member(
            &mut self.pinned_live.borrow_mut(),
            self.pinned_count.get(),
            place,
        );
        self.pinned_count.set(count);
        reference
    }

    /// Queue a pinned task of this worker, on this worker.
    fn push_pinned(&self, task: Runnable<Header>) {
        let mut pinned = self.pinned.borrow_mut();
        queue::push_pinned(&mut pinned, task);
        let count = &self.home.shared.workers[self.home.worker].pinned;
        count.store(pinned.len(), Relaxed);
    }

    fn pop_pinned(&self) -> Option<Runnable<Header>> {
        let mut pinned = self.pinned.borrow_mut();
        let task = queue::pop_front(&mut pinned)?;
        let count = &self.home.shared.workers[self.home.worker].pinned;
        count.store(pinned.len(), Relaxed);
        Some(task)
    }
}

impl Queue {
    /// F1: a task has ended. Ring for the toll after the lock, and drop the reference.
    #[must_use = "a waiting shutdown would not hear of it"]
    fn forget(&mut self, left: Option<Left>) -> Forgotten {
        left.map(|Left(place, _retired)| self.roll.leave(place))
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
        let pinned = task.header().pinned;
        self.queue.enqueue(self.worker.number, task, pinned, false)
    }

    /// A task that was woken by this worker.
    fn push_woken(&mut self, task: Runnable<Header>) -> Queued {
        let pinned = task.header().pinned;
        self.queue.enqueue(self.worker.number, task, pinned, true)
    }

    fn give(&mut self, task: Runnable<Header>) -> Result<Queued, Runnable<Header>> {
        let pinned = task.header().pinned;
        self.queue.give(self.worker.number, task, pinned)
    }

    fn keep(&mut self, group: &mut Vec<Runnable<Header>>) {
        self.queue.keep(self.worker.number, group).by_itself();
    }

    fn hand(&mut self, group: &mut Vec<Runnable<Header>>) -> Option<Queued> {
        self.queue.hand(self.worker.number, group)
    }

    fn haul(&mut self, taken: Vec<Runnable<Header>>) {
        self.queue.haul(self.worker.number, taken).by_itself();
    }
}
impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.worker.movable.store(self.queue.movable(), Relaxed);
        self.worker.queued.store(self.queue.len(), Relaxed);
    }
}

impl Worker {
    fn new(number: usize) -> Self {
        Self {
            number,
            queue: Mutex::new(Queue::new(Roll::default())),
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

    /// The same for the tasks of a batch, counted apart.
    fn lock_for_push(&self) -> Locked<'_> {
        Locked {
            queue: lock_counted(&self.queue, Count::Pushes, Count::PushesContended),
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

    fn finished(&self, retired: Retired) -> Later {
        // Before anybody sees the output, so that whoever waited for this task finds the place free.
        // Whoever gets the place hears of it only after that, because a waker can block.
        let mut later = Later::default();
        if let Some(limit) = &self.limit {
            later = limit.leave(self);
        }
        if self.seated {
            later = later.and(self.home.leave_seat());
        }
        self.unlist(retired);
        later
    }
}

impl Header {
    /// The task leaves the list of its worker, now or with the next use of the lock. This runs no code of
    /// a user, because the output is not there yet: a ring wakes a thread that shuts the runtime down.
    fn unlist(&self, retired: Retired) {
        let place = self.slot.load(Relaxed);
        if place == UNLISTED {
            return;
        }
        let left = Left(place, retired);
        if self.pinned {
            // Only its worker runs and destroys a pinned task.
            let current = current().expect("a pinned task ended elsewhere");
            drop(current.unlist_pinned(left));
            return;
        }
        if let Some(current) = current() {
            if Arc::ptr_eq(&current.home, &self.home) {
                let Some(before) = current.ended.replace(Some(left)) else {
                    return;
                };
                drop(self.home.forget(before));
                return;
            }
        }
        drop(self.home.forget(left));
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
    fn forget(&self, left: Left) -> Option<Reference<Header>> {
        let worker = &self.shared.workers[self.worker];
        let forgotten = worker.lock().queue.forget(Some(left));
        let (reference, toll) = forgotten?;
        self.shared.bell.ring(toll);
        reference
    }
}

/// A worker between the steps in `duty`.
struct Asleep<'a, const SWEEP: bool> {
    shared: &'a Shared,
    current: &'a Current,
    own: &'a mut Own,
}

impl<'a, const SWEEP: bool> Asleep<'a, SWEEP> {
    fn new(shared: &'a Shared, current: &'a Current, own: &'a mut Own) -> Self {
        // Before the park CAS: the lookout must not consume a sleeper's queue ring.
        #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
        if shared.owns_events() {
            shared.lookout.enter_owner(own.me);
        } else {
            shared.lookout.enter();
        }
        Self {
            shared,
            current,
            own,
        }
    }
}

impl<const SWEEP: bool> Sleeper for Asleep<'_, SWEEP> {
    fn ends(&mut self) -> bool {
        self.shared.phase.now().leave_park(self.current.may_tell())
    }

    fn has_work(&mut self, _: &mut Me) -> bool {
        self.shared.has_work(self.own.me)
    }

    fn waits_at(&mut self, _: &mut Me, peer: usize) -> bool {
        let shared = self.shared;
        shared.workers[peer].lock().has_offer(&shared.driver.duty)
    }

    fn wait(&mut self, _: &mut Me, in_queue: bool, limited: bool) {
        let limit = limited.then_some(self.own.patrol);
        let (me, scratch) = (self.own.me, &mut self.own.scratch);
        let driver = self.shared.event_driver(me);
        let in_queue = in_queue || self.shared.owns_events();
        #[cfg(feature = "replacement-candidate")]
        self.current.turn.transfer(driver, in_queue);
        #[cfg(feature = "counters")]
        driver.before_wait(in_queue, limit);
        if SWEEP && in_queue {
            #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
            {
                let index = if self.shared.owns_events() { me } else { 0 };
                driver.wait_private(&self.shared.parks[index], limit, scratch);
            }
        } else {
            driver.wait(me, in_queue, limit, scratch);
        }
        #[cfg(feature = "counters")]
        driver.after_wait(
            scratch,
            limit,
            self.shared.phase.now() != Stage::Open,
            self.shared.workers[me].queued.load(Relaxed) != 0,
        );
    }

    fn has_events(&mut self) -> bool {
        self.shared.driver.has_events(&self.own.scratch)
    }

    fn keep(&mut self, waited: bool) {
        self.own.kept = Some(waited);
    }

    fn kept(&mut self) -> Option<bool> {
        // Both sleep paths ask exactly once, after leave and before any user waker.
        #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
        if self.shared.owns_events() {
            self.shared.lookout.leave_owner(self.own.me);
        } else {
            self.shared.lookout.leave();
        }
        self.own.kept.take()
    }

    fn deliver(&mut self, _: &mut Me, waited: bool) {
        if !self.shared.owns_events() && (!LAZY_ROLE || self.shared.watch.is_none()) {
            self.shared.driver.attend(None);
        }
        if waited {
            self.shared.deliver(self.own);
        }
    }

    fn patrol(&mut self, _: &mut Me) {
        count(Count::Limits, 1);
        count(Count::Looks, 1);
        self.shared.patrol(self.own, sys::time::now(), true);
    }

    fn ring(&mut self, ring: RingAt) {
        self.shared.ring(ring);
    }

    fn note(&mut self, what: Note) {
        let what = match what {
            Note::Parks => Count::Sleeps,
            Note::Relieves => Count::Relieved,
        };
        count(what, 1);
    }
}

fn distribution(start: usize, count: usize) -> impl Iterator<Item = usize> {
    // Reduce before scanning so cursor wrap cannot repeat one worker and miss another.
    let start = start % count;
    (start..count).chain(0..start)
}

#[test]
fn distribution_visits_each_worker_at_cursor_wrap() {
    for count in (1..=MOST_WORKERS).step_by(if cfg!(miri) { 21 } else { 1 }) {
        for start in (usize::MAX - count)..=usize::MAX {
            let scan: Vec<_> = distribution(start, count).collect();
            let mut sorted = scan.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, (0..count).collect::<Vec<_>>(), "scan {scan:?}");
            assert_eq!(scan[0], start % count);
        }
    }
}

impl Shared {
    fn owns_events(&self) -> bool {
        cfg!(feature = "own-event-queues") && !self.shards.is_empty()
    }

    fn event_driver(&self, worker: usize) -> &Arc<Driver> {
        if self.owns_events() {
            &self.shards[worker]
        } else {
            &self.driver
        }
    }

    fn registration(&self, worker: Option<usize>, socket: bool) -> (Arc<Driver>, Option<usize>) {
        if !self.owns_events() {
            return (self.driver.clone(), worker);
        }
        let next = || self.next_source.fetch_add(1, Relaxed) % self.shards.len();
        let shard = if socket {
            next()
        } else {
            worker.unwrap_or_else(next)
        };
        (
            self.shards[shard].clone(),
            (worker == Some(shard)).then_some(0),
        )
    }

    fn ring(&self, ring: RingAt) {
        if self.owns_events() {
            self.event_driver(ring.worker).interrupt();
        } else {
            self.driver.ring(ring);
        }
    }

    fn wake(&self, call: crate::marks::Wake) {
        if let Some(ring) = self.driver.duty.wake(call) {
            self.ring(ring);
        }
    }

    fn event_drivers(&self) -> impl Iterator<Item = &Driver> {
        let drivers = if self.owns_events() {
            &self.shards
        } else {
            std::slice::from_ref(&self.driver)
        };
        drivers.iter().map(Arc::as_ref)
    }

    fn close_events(&self) -> Later {
        self.event_drivers()
            .fold(Later::default(), |later, driver| later.and(driver.close()))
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
        let Some(here) = here else {
            return self.distribute(task);
        };
        let mut locked = self.workers[here].lock();
        if locked.queue.closed {
            drop(locked);
            return self.distribute(task);
        }
        #[cfg(feature = "replacement-candidate")]
        let offer = self.driver.has_alarm_lookout()
            && !current.as_ref().is_some_and(|c| c.turn.direct(&task));
        locked.push_woken(task).by_itself();
        let pile = locked.pile();
        #[cfg(feature = "replacement-candidate")]
        let pile = if offer {
            Pile::behind(here, locked.queue.movable())
        } else {
            pile
        };
        drop(locked);
        if let Some(current) = current {
            current
                .woken
                .set(current.woken.get().map(|count| count + 1));
        }
        self.offer(pile);
    }

    /// Give a task from outside to the workers in turn. Not inline, so that a wake on a worker stays as
    /// short as it is.
    #[inline(never)]
    fn distribute(&self, mut task: Runnable<Header>) {
        let count = self.workers.len();
        let start = self.turn.fetch_add(1, Relaxed);
        for worker in distribution(start, count) {
            match self.give(worker, task) {
                Ok(()) => return,
                Err(back) => task = back,
            }
        }
        // All workers have ended. This thread holds the right and destroys the future. A shutdown
        // waits for that, because the task leaves its roll only then.
        self.exits.destroy(task);
    }

    /// Queue a task at a worker that is not the current one.
    fn give(&self, worker: usize, task: Runnable<Header>) -> Result<(), Runnable<Header>> {
        let mut locked = self.workers[worker].lock();
        let queued = locked.give(task)?;
        let movable = locked.queue.movable();
        self.tell(queued.after_unlock(locked), movable);
        Ok(())
    }

    /// Wake whoever waited for the events of the last look.
    fn deliver(&self, own: &mut Own) {
        self.measure();
        if self.owns_events() || self.spread == Spread::Own {
            self.event_driver(own.me).deliver(&mut own.scratch);
            return;
        }
        // The tasks go into the own queue first, where others see them. A waker can be code of the
        // program and block, and then nothing that was woken before it may wait for that.
        let current = current().expect("only a worker delivers");
        current.woken.set(Some(0));
        self.driver.deliver(&mut own.scratch);
        if let Some(woken @ 1..) = current.woken.take() {
            self.place(own, woken);
        }
    }

    /// Move the last `woken` tasks of the own queue to where they should wait. `../../ritsu/src/core/place.rs` has the
    /// choice. What is read here may be out of date. Then a queue gets too long, but no task is
    /// lost. No code of the program runs in here.
    fn place(&self, own: &mut Own, woken: usize) {
        let me = own.me;
        let count = self.workers.len();
        let others = (u64::MAX >> (64 - count)) & !(1 << me);
        let asleep = self.driver.duty.sleepers();
        if asleep & others == others {
            // A small load stays on one worker.
            return;
        }
        self.note_turns(own, asleep);
        if self.spread == Spread::Surplus {
            return self.give_surplus(own, !asleep & !own.stuck & others);
        }
        for (length, worker) in own.lengths.iter_mut().zip(&self.workers) {
            let queued = worker.queued.load(Relaxed) + worker.pinned.load(Relaxed);
            *length = u32::try_from(queued).unwrap_or(u32::MAX);
        }
        let mut locked = self.workers[me].lock();
        // Others may have taken some, from the front. One from outside may have come behind them, and
        // then it moves in place of one of these.
        let kept = locked.queue.deque_len().saturating_sub(woken);
        let moved = locked.queue.deque_len() - kept;
        own.lengths[me] = own.lengths[me].saturating_sub(moved as u32);
        let stuck = match self.spread {
            // Then this worker is the only one to choose.
            Spread::Stay => u64::MAX,
            _ => own.stuck,
        };
        let mut choice = Batch::new(me, HOME, asleep, stuck, &own.lengths);
        choice.scatter(
            locked.queue.drain(kept),
            &mut own.lengths,
            &mut own.groups,
            |task| {
                match self.spread {
                    // Tasks of one listener are listed at one worker, so its number alone would make
                    // that the home of all.
                    Spread::Home => {
                        let slot = task.header().slot.load(Relaxed) as usize;
                        Some(slot.wrapping_add(task.header().home.worker) % count)
                    }
                    Spread::Own | Spread::Stay | Spread::Surplus | Spread::Shortest => None,
                }
            },
        );
        // These were offered when they were woken.
        locked.keep(&mut own.groups[me]);
        locked.has_offer(&self.driver.duty);
        drop(locked);
        // Each group is told before the next is queued, so that no worker waits for all.
        for peer in self.others(me) {
            let mut group = std::mem::take(&mut own.groups[peer]);
            self.hand_or_keep(me, peer, &mut group);
            own.groups[peer] = group;
        }
    }

    /// Look at two of these workers only, and give the one with less to do half of the difference.
    fn give_surplus(&self, own: &mut Own, candidates: u64) {
        let me = own.me;
        let count = candidates.count_ones();
        if count == 0 {
            return;
        }
        let length = |worker: usize| {
            let worker = &self.workers[worker];
            worker.queued.load(Relaxed) + worker.pinned.load(Relaxed)
        };
        let mut pick = || {
            // Xorshift. It never becomes zero.
            own.dice ^= own.dice << 13;
            own.dice ^= own.dice >> 17;
            own.dice ^= own.dice << 5;
            let bits = (0..own.dice % count).fold(candidates, |bits, _| bits & (bits - 1));
            bits.trailing_zeros() as usize
        };
        let (one, two) = (pick(), pick());
        let peer = if length(two) < length(one) { two } else { one };
        let surplus = length(me).saturating_sub(length(peer)) / 2;
        if surplus <= SURPLUS {
            return;
        }
        let mut group = std::mem::take(&mut own.groups[peer]);
        let mut locked = self.workers[me].lock();
        locked.queue.surplus(&mut group, surplus);
        locked.has_offer(&self.driver.duty);
        drop(locked);
        self.hand_or_keep(me, peer, &mut group);
        own.groups[peer] = group;
    }

    /// Queue a group at another worker, or at the own one if that has ended.
    fn hand_or_keep(&self, me: usize, peer: usize, group: &mut Vec<Runnable<Header>>) {
        if group.is_empty() || self.hand(peer, group) {
            return;
        }
        // This one has not ended, because it still delivers.
        let mut locked = self.workers[me].lock();
        debug_assert!(!locked.queue.closed);
        locked.keep(group);
        let pile = locked.pile();
        drop(locked);
        self.offer(pile);
    }

    /// Queue movable tasks at another worker. If that has ended, they stay in `group`, and this
    /// returns false.
    fn hand(&self, worker: usize, group: &mut Vec<Runnable<Header>>) -> bool {
        let mut locked = self.workers[worker].lock_for_push();
        let moved = group.len();
        let Some(queued) = locked.hand(group) else {
            return false;
        };
        count(Count::Pushed, moved);
        let movable = locked.queue.movable();
        self.tell(queued.after_unlock(locked), movable);
        true
    }

    /// Find workers in a long turn. Nobody writes down when a turn began, because that would cost
    /// each turn. So compare its number with that of an earlier delivery.
    fn note_turns(&self, own: &mut Own, asleep: u64) {
        let now = sys::time::now();
        let is_later = now.duration_since(own.turns_read) >= LOOK_AFTER;
        for (peer, worker) in self.workers.iter().enumerate() {
            let turn = worker.turns.load(Relaxed);
            let is_same = own.turns[peer] == turn;
            if !is_same {
                own.stuck &= !(1 << peer);
            } else if is_later {
                own.stuck |= 1 << peer;
            }
            if is_later {
                // A sleeper begins no turn. It is not stuck if it has just woken up next time.
                let sleeps = asleep & (1 << peer) != 0;
                own.turns[peer] = turn.wrapping_sub(u32::from(sleeps));
            }
        }
        if is_later {
            own.turns_read = now;
        }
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
    fn tell(&self, queued: Queued, movable: usize) {
        let worker = queued.worker();
        let pile = match self.driver.duty.tell(queued) {
            Ok(call) => {
                self.wake(call);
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
                self.wake(call);
            }
        }
    }

    /// Take half of the movable tasks of another worker, or its only one.
    fn steal(&self, thief: usize, victim: usize, taken: &mut Vec<Runnable<Header>>) -> bool {
        taken.reserve(self.haul.min(HAUL));
        loop {
            let mut locked = self.workers[victim].lock();
            if !locked.has_offer(&self.driver.duty) {
                return false;
            }
            let half = locked.queue.half(self.haul);
            if taken.capacity() < half {
                // A custom haul can exceed the initial reservation. Retry after growing outside the lock.
                drop(locked);
                taken.reserve(half);
                continue;
            }
            locked.queue.take_into(half, taken);
            // The last one ends the offer.
            locked.has_offer(&self.driver.duty);
            break;
        }
        count(Count::Moves, taken.len());
        let mut own = self.workers[thief].lock();
        // Only a worker that still runs steals, so the queue is open.
        own.keep(taken);
        let pile = own.pile();
        drop(own);
        self.offer(pile);
        true
    }

    fn others(&self, me: usize) -> impl Iterator<Item = usize> {
        let count = self.workers.len();
        (1..count).map(move |offset| (me + offset) % count)
    }

    /// Look for spare work. Reads one word if there is none.
    fn search(&self, place: &mut Me, taken: &mut Vec<Runnable<Header>>) -> bool {
        let me = place.worker();
        let offers = self.driver.duty.offers(place);
        // Begin behind the own number, so that not everybody goes to the first queue.
        let later = offers & (u64::MAX << me);
        [later, offers & !later].into_iter().any(|mut offers| {
            while offers != 0 {
                let peer = offers.trailing_zeros() as usize;
                offers &= offers - 1;
                if self.steal(me, peer, taken) {
                    return true;
                }
            }
            false
        })
    }

    /// Look at the others. An idle worker looks at all of them and takes any task that
    /// waits, so that none waits longer than the time between two looks. Only one sleeper
    /// does this, see `duty`.
    ///
    /// A busy one only helps a worker that is in the same turn as before. It looks at the
    /// next one that is awake, and further only if that one is stuck. So each worker is
    /// looked at by one other, and the cost for each does not grow with their number.
    ///
    /// Returns whether there is something to run.
    fn patrol(&self, own: &mut Own, now: Instant, idle: bool) -> bool {
        let Some(watch) = self.watch else {
            return false;
        };
        own.patrol = later(now, watch);
        for peer in self.others(own.me) {
            if self.driver.duty.is_asleep(peer) {
                continue;
            }
            count(Count::Reads, 1);
            let turns = self.workers[peer].turns.load(Relaxed);
            let stuck = patrol::note_turn(&mut own.seen[peer], turns);
            if stuck || idle {
                self.steal(own.me, peer, &mut own.stolen);
            }
            if !stuck && !idle {
                if self.level {
                    self.level(own.me, peer);
                }
                break;
            }
        }
        self.has_work(own.me)
    }

    /// Two busy workers with queues of different length serve new events at different speed.
    /// Take half of the difference.
    fn level(&self, me: usize, peer: usize) {
        let mine = self.workers[me].movable.load(Relaxed);
        let theirs = self.workers[peer].movable.load(Relaxed);
        if theirs > 2 * mine + 16 {
            let taken = self.workers[peer].lock().queue.take((theirs - mine) / 2);
            count(Count::Moves, taken.len());
            let mut own = self.workers[me].lock();
            own.haul(taken);
            let pile = own.pile();
            drop(own);
            self.offer(pile);
        }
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
    fn work<const SWEEP: bool>(&self, current: &Current, own: &mut Own, place: &mut Me) {
        let me = own.me;
        let worker = &self.workers[me];
        let driver = self.event_driver(me);
        let owned = self.owns_events();
        let mut again = None;
        let mut pinned_turn = false;
        let mut turn = 0u32;
        let (mut turns, mut looked) = (0, sys::time::now());
        loop {
            turn = turn.wrapping_add(1);
            worker.turns.store(turn, Relaxed);
            turns += 1;
            // A worker with an empty shard must still check its peers.
            let used = (SWEEP && owned) || driver.duty.is_used();
            if used || (!owned && turn.is_multiple_of(READ_CLOCK)) {
                let now = sys::time::now();
                #[cfg(all(feature = "one-cpu-yield", target_os = "linux", not(ritsu_model)))]
                let mut yield_for_events = false;
                if used && (turns >= LOOK_AT_EVENTS || now.duration_since(looked) >= LOOK_AFTER) {
                    #[cfg(all(feature = "one-cpu-yield", target_os = "linux", not(ritsu_model)))]
                    let long_turn = turns == 1 && now.duration_since(looked) >= LOOK_AFTER;
                    (turns, looked) = (0, now);
                    let fetched = if SWEEP {
                        #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
                        self.sweep(own, place, &mut again);
                        false
                    } else if owned {
                        driver.look_owned(&mut own.scratch);
                        true
                    } else {
                        self.driver.look(place, &mut own.scratch)
                    };
                    // With lazy preemption Linux only marks this thread when it wakes the other
                    // worker, and acts on the mark at the next return from the kernel. Without a
                    // system call that is the tick. Any call does. `sched_yield` would also give up
                    // the slice, and the task in `again` stays here, so that nobody takes it and
                    // both workers compute.
                    #[cfg(all(
                        feature = "replacement-candidate",
                        target_os = "linux",
                        not(ritsu_model)
                    ))]
                    if !fetched && self.crowded {
                        #[cfg(feature = "counters")]
                        crate::metrics::kernel_entry();
                        let _ = std::os::unix::process::parent_id();
                    }
                    #[cfg(all(feature = "one-cpu-yield", target_os = "linux", not(ritsu_model)))]
                    {
                        yield_for_events = !SWEEP && self.yield_for_events && long_turn && !fetched;
                    }
                    if fetched {
                        // While this worker searches, nobody else is called for spare work.
                        self.driver.duty.found(place);
                        // A waker can be code of the program and block. So nothing that others could
                        // run may be in the hand of this worker when it calls one.
                        let holds = again
                            .as_ref()
                            .is_some_and(|task: &Runnable<Header>| !task.header().pinned);
                        if !holds {
                            self.deliver(own);
                        } else if driver.has_events(&own.scratch) {
                            let mut locked = worker.lock();
                            if let Some(task) = again.take() {
                                locked.push(task).by_itself();
                            }
                            let left = locked.queue.movable();
                            drop(locked);
                            self.offer(Pile::behind(me, left));
                            self.deliver(own);
                        }
                        // Otherwise nothing came. A timer that is due by now waits for the next look,
                        // because `deliver` reads the clock again and would call its waker.
                    }
                }
                if !owned && now >= own.patrol {
                    count(Count::Looks, usize::from(self.watch.is_some()));
                    self.patrol(own, now, false);
                }
                #[cfg(all(feature = "one-cpu-yield", target_os = "linux", not(ritsu_model)))]
                if let Some(task) = again.take_if(|task| yield_for_events && !task.header().pinned)
                {
                    // Offer the runnable before the OS can put this worker aside.
                    let mut locked = worker.lock();
                    locked.push(task).by_itself();
                    let pile = locked.pile();
                    drop(locked);
                    self.offer(pile);
                    std::thread::yield_now();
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
                if let Some(task) = again.take() {
                    locked.push(task).by_itself();
                }
                if next.is_none() {
                    next = locked.queue.pop();
                }
                left = locked.queue.movable();
                drop(locked);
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
            let Some(task) = next else {
                if !self.search(place, &mut own.stolen) {
                    let mut sleeper: Asleep<SWEEP> = Asleep::new(self, current, own);
                    if owned {
                        self.driver.duty.sleep_owned(place, &mut sleeper, false);
                    } else {
                        self.driver.duty.sleep(place, &mut sleeper);
                    }
                    // The sleep was a look as well.
                    (turns, looked) = (0, sys::time::now());
                    if !owned && patrol::after_nap(looked, own.patrol) {
                        // The lookout sees no sleeper if each nap falls between two of its looks. So the
                        // end of a nap is one of the two looks at a turn that does not end. It is not in
                        // `Count::Looks`: whoever the lookout calls ends a sleep, and the call has helped.
                        let idle = !lookout_watches(self.watch);
                        count(Count::Looks, usize::from(idle && self.watch.is_some()));
                        self.patrol(own, looked, idle);
                    }
                }
                continue;
            };
            self.driver.duty.found(place);
            self.driver.attend_if_calling();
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
            #[cfg(feature = "replacement-candidate")]
            if current.turn.owes_wait() {
                if let Some(left) = current.ended.take() {
                    // The next queue turn owes a retirement, even if the timer was cancelled.
                    current.ended.set(Some(left));
                } else if again.is_none() {
                    let mut sleeper = Asleep::<SWEEP>::new(self, current, own);
                    self.driver.duty.sleep(place, &mut sleeper);
                    (turns, looked) = (0, sys::time::now());
                    if patrol::after_nap(looked, own.patrol) {
                        self.patrol(own, looked, false);
                    }
                }
                // A token, queued work or a self-wake can bypass wait altogether.
                current.turn.transfer(driver, false);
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
    fn retire<const SWEEP: bool>(&self, current: &Current, own: &mut Own, place: &mut Me) {
        let me = own.me;
        let worker = &self.workers[me];
        self.driver.duty.found(place);
        self.driver.attend_if_calling();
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
            let (next, done) = locked
                .queue
                .retire_one(current.pop_pinned(), current.pinned_count.get());
            // W1, if somebody cancels the tasks while another thread still waits for them.
            let toll = closing::retirement_toll(&mut locked.queue.roll, done);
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
                    let mut sleeper: Asleep<SWEEP> = Asleep::new(self, current, own);
                    if self.owns_events() {
                        self.driver.duty.sleep_owned(place, &mut sleeper, true);
                    } else {
                        self.driver.duty.sleep_at_end(place, &mut sleeper);
                    }
                }
            }
        }
        // A caller that waits for this worker also joins it. So it counts only when nothing of a user
        // is left to run.
        self.exits.leave(me, self.workers.len(), || {
            #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
            self.lookout.stop();
            self.exits.announce(self.close_events());
        });
        // If no thread could be started, the calls ran here and can have ended a task.
        if let Some(left) = current.ended.take() {
            drop(current.home.forget(left));
        }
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
        let stage = self.phase.now();
        if !stage.stops_polling() {
            self.tell_pinned_gone(current);
            return false;
        }
        if stage == Stage::Stopping {
            // A refused waiter can release this worker before the closer reaches E2.
            self.close();
        }
        true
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

    fn stop_polling(&self) {
        // E1. Publish the immediate stop before refusal can wake a waiter.
        self.phase.raise(Stage::Stopping);
        self.refuse();
    }

    fn close(&self) {
        self.stop_polling();
        // E2
        self.phase.raise(Stage::Ending);
        self.unpark_all();
    }

    fn unpark_all(&self) {
        for worker in 0..self.workers.len() {
            if self.owns_events() {
                if let Some(ring) = self.driver.duty.notify(worker) {
                    self.ring(ring);
                }
            } else {
                self.driver.unpark(worker);
            }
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
    #[cfg_attr(feature = "runtime-debug", track_caller)]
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
    #[cfg_attr(feature = "runtime-debug", track_caller)]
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

    /// Wake after this time, from a worker of this runtime or after its end from the process queue.
    pub(crate) fn alarm(&self, after: Duration, waker: &Waker) -> (Arc<Driver>, Alarm) {
        let current = current();
        let here = current.filter(|current| std::ptr::eq(&*current.home.shared, self.shared()));
        let worker = here.map(|current| current.home.worker);
        let (home, worker) = self.shared().registration(worker, false);
        crate::source::alarm(home, worker, later(sys::time::now(), after), waker)
    }

    fn next_home(&self) -> &Arc<Home> {
        let next = self.shared().turn.fetch_add(1, Relaxed) % self.0.len();
        &self.0[next]
    }

    /// Start a task whose place in its scope is already taken. If the runtime is full or refuses, the
    /// place goes back and the future too. If a shutdown begins just now, then the future is dropped and the
    /// handle says so.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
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
    #[cfg_attr(feature = "runtime-debug", track_caller)]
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

    /// Public adapter: share the scope line, but return the permit on shutdown.
    #[allow(dead_code, reason = "the public adapter is wired at core replacement")]
    pub(crate) async fn retry_seat(&self) -> Result<Seat, NoRoom> {
        crate::base::checkpoint().await;
        if !self.is_open() {
            return Err(NoRoom::Closed);
        }
        let seat = match self.try_seat() {
            Some(seat) => seat,
            None => self.seat().await?,
        };
        if self.is_open() {
            Ok(seat)
        } else {
            Err(NoRoom::Closed)
        }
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

    #[cfg_attr(feature = "runtime-debug", track_caller)]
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
        let queued = queued.after_unlock(locked);
        if here {
            queued.by_itself();
            #[cfg(feature = "replacement-candidate")]
            let pile = if shared.driver.has_alarm_lookout() {
                Pile::behind(home.worker, movable)
            } else {
                pile
            };
            shared.offer(pile);
        } else {
            shared.tell(queued, movable);
        }
        handle
    }
}

#[cfg(all(test, not(ritsu_model)))]
#[path = "runtime/retry_tests.rs"]
mod retry_tests;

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
#[cfg_attr(feature = "runtime-debug", track_caller)]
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

/// What did not end in time.
#[derive(Debug, PartialEq, Eq)]
pub struct Stuck {
    /// The numbers of the workers that are left. Each is in a poll or a destructor.
    pub workers: Vec<usize>,
    /// Sum of the listed tasks, excluding [local](crate::local) ones. The lists are read in turn,
    /// not as one snapshot. A retired task can still be awaiting removal. Once all workers have
    /// left, a thread outside can still hold a runnable or be destroying its future; it will not
    /// poll that future.
    pub tasks: usize,
    /// For each of them the innermost future that it polls or destroys and that was wrapped with
    /// `ritsu::diagnostics::instrument`.
    #[cfg(feature = "diagnostics")]
    pub task_names: Vec<Option<&'static str>>,
}

impl Stuck {
    fn new(workers: Vec<usize>, tasks: usize, _shared: &Shared) -> Self {
        Self {
            tasks,
            #[cfg(feature = "diagnostics")]
            task_names: workers.iter().map(|&at| _shared.probe.name(at)).collect(),
            workers,
        }
    }
}

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.workers.is_empty() {
            return write!(f, "tasks left to threads outside: {}", self.tasks);
        }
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
    own_event_queues: bool,
    watch: Option<Duration>,
    haul: usize,
    batch: usize,
    level: bool,
    spread: Spread,
    limit: Option<usize>,
    name: String,
}

/// Which queues get the tasks of a batch of events. For experiments, see
/// `docs/task-core-queues.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spread {
    /// The one of the worker that took the events.
    Own,
    /// The same, but the tasks are taken back and sorted as for `Shortest`. It shows what that
    /// costs without what it gains.
    Stay,
    /// The shortest ones.
    Shortest,
    /// The own one, but if it is much longer than the shorter one of two others, then that one gets half of
    /// the difference in one piece.
    Surplus,
    /// Each task has a worker, unless that is asleep, in a long turn or has much more to do than
    /// others.
    Home,
}

impl Builder {
    /// A runtime with this many threads, from 1 to 64. See [`Builder::build`].
    pub fn new(workers: usize) -> Self {
        Self {
            workers,
            own_event_queues: false,
            watch: Some(WATCH),
            haul: HAUL,
            batch: BATCH,
            level: true,
            spread: SPREAD,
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

    /// How often a worker looks at the others, 1 ms by default. Tests use None, so that it
    /// cannot hide a lost wake. With `adaptive-lookout`, sleeping workers delegate the
    /// default patrol to the lookout; other intervals retain worker patrols.
    pub fn watch(mut self, every: Option<Duration>) -> Self {
        self.watch = every;
        self
    }

    /// Use per-worker event queues and one adaptive lookout for this experiment.
    #[cfg(all(feature = "own-event-queues", not(ritsu_model)))]
    #[doc(hidden)]
    pub fn own_event_queues(mut self) -> Self {
        self.own_event_queues = true;
        self
    }

    /// Select shared (`false`) or worker-owned (`true`) event queues for the
    /// replacement screen. Both use the adaptive lookout.
    #[cfg(all(feature = "replacement-candidate", not(ritsu_model)))]
    pub fn replacement_candidate(mut self, owned: bool) -> Self {
        self.own_event_queues = owned;
        self
    }

    /// The most tasks that move at once and the most events of one look at the kernel. For
    /// experiments.
    pub fn sizes(mut self, tasks: usize, events: usize) -> Self {
        assert!(tasks > 0 && events > 0);
        (self.haul, self.batch) = (tasks, events);
        self
    }

    /// Whether busy workers even out their queues. For experiments.
    pub fn level(mut self, level: bool) -> Self {
        self.level = level;
        self
    }

    /// Which queues get the tasks of a batch of events. For experiments.
    pub fn spread(mut self, spread: Spread) -> Self {
        self.spread = spread;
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
        let owned = self.own_event_queues;
        let (duty, places) = Duty::new(
            self.workers,
            !owned && self.watch.is_some() && !lookout_watches(self.watch),
        );
        #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
        let lookout = Arc::new(Lookout::new());
        let (driver, shards) = if owned {
            let descriptors = crate::driver::Descriptors::default();
            let first = Arc::new(Driver::owned(duty, descriptors.clone())?);
            let shards = std::iter::once(Ok(first.clone()))
                .chain((1..self.workers).map(|_| {
                    Driver::owned(Duty::new(1, false).0, descriptors.clone()).map(Arc::new)
                }))
                .collect::<io::Result<Box<[_]>>>()?;
            (first, shards)
        } else {
            let driver = Driver::new(self.workers, duty)?;
            #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
            let driver = if lookout_watches(self.watch) {
                driver.with_alarm_lookout(lookout.clone())
            } else {
                driver
            };
            (Arc::new(driver), Box::default())
        };
        #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
        let parks = if std::thread::available_parallelism().is_ok_and(|n| self.workers > n.get()) {
            let drivers = if owned {
                &*shards
            } else {
                std::slice::from_ref(&driver)
            };
            drivers
                .iter()
                .map(|d| d.split_wait())
                .collect::<io::Result<Box<[_]>>>()?
        } else {
            Box::default()
        };
        let shared = Arc::new(Shared {
            #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
            parks,
            workers: (0..self.workers).map(Worker::new).collect(),
            driver,
            shards,
            next_source: AtomicUsize::new(0),
            #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
            lookout,
            turn: AtomicUsize::new(0),
            phase: Phase::default(),
            bell: Bell::default(),
            watch: self.watch,
            #[cfg(all(feature = "one-cpu-yield", target_os = "linux", not(ritsu_model)))]
            yield_for_events: !owned
                && self.workers > 1
                && std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() == 1),
            #[cfg(all(
                feature = "replacement-candidate",
                target_os = "linux",
                not(ritsu_model)
            ))]
            crowded: std::thread::available_parallelism()
                .is_ok_and(|cpus| self.workers > cpus.get()),
            haul: self.haul,
            batch: self.batch,
            level: self.level,
            spread: self.spread,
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
            #[cfg(feature = "runtime-debug")]
            _debug_environment: crate::debug::from_env(),
            #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
            lookout: None,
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
        // Spawn last, while the builder can still report failure and before the first task.
        // A model without a watch is about lost wakes, and time stands still there.
        #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
        if cfg!(not(ritsu_model)) || lookout_watches(self.watch) {
            runtime.lookout = Some(
                sys::thread::Builder::new()
                    .name(format!("{}-lookout", self.name))
                    .spawn(move || shared.keep_watch())?,
            );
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
    #[cfg(feature = "runtime-debug")]
    crate::debug::worker();
    let current = Rc::new(Current {
        pinned: RefCell::default(),
        pinned_live: RefCell::default(),
        pinned_count: Cell::new(0),
        told: Cell::new(false),
        woken: Cell::new(None),
        #[cfg(feature = "replacement-candidate")]
        turn: self_wait::Turn::default(),
        home,
        homes,
        ended: Cell::new(None),
        limit: RefCell::new(None),
    });
    CURRENT.with(|slot| *slot.borrow_mut() = Some(current.clone()));
    let shared = current.home.shared.clone();
    shared.probe.enter(me.worker());
    let peers = if shared.owns_events() {
        0
    } else {
        shared.workers.len()
    };
    let mut own = Own {
        me: me.worker(),
        seen: vec![None; peers],
        patrol: sys::time::now(),
        scratch: Scratch::new(shared.batch),
        stolen: Vec::new(),
        kept: None,
        groups: (0..peers).map(|_| Vec::new()).collect(),
        lengths: vec![0; peers],
        turns: vec![0; peers],
        turns_read: sys::time::now(),
        stuck: 0,
        dice: me.worker() as u32 + 1,
    };
    // Specialize both loops once, not a parallelism test on every turn or park.
    #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
    let sweep = !shared.parks.is_empty();
    #[cfg(not(all(feature = "few-cpus", target_os = "linux", not(ritsu_model))))]
    let sweep = false;
    if sweep {
        shared.work::<true>(&current, &mut own, &mut me);
        shared.retire::<true>(&current, &mut own, &mut me);
    } else {
        shared.work::<false>(&current, &mut own, &mut me);
        shared.retire::<false>(&current, &mut own, &mut me);
    }
    // From here on this thread counts as outside.
    CURRENT.with(|slot| slot.borrow_mut().take());
}

/// The threads of a runtime. Dropping it cancels all tasks and waits for the workers, without a limit.
/// It does not wait for a thread outside that wakes or aborts a task just now, because that one may
/// never go on. The future is then destroyed there and later. [`Runtime::shutdown`] waits and tells.
pub struct Runtime {
    spawner: Spawner,
    threads: Vec<Option<sys::thread::JoinHandle<()>>>,
    #[cfg(feature = "runtime-debug")]
    _debug_environment: Option<crate::debug::CaptureOnDrop>,
    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    lookout: Option<sys::thread::JoinHandle<()>>,
}

impl Runtime {
    /// Start tasks from other threads.
    pub fn spawner(&self) -> Spawner {
        self.spawner.clone()
    }

    /// See [`Spawner::spawn`].
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn spawn<F>(&self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn(future)
    }

    /// Run a future on this thread until it is ready. The tasks it spawns run on the
    /// workers.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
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
    /// Ok says that all workers have left the runtime and all tasks are gone. A thread outside that wakes
    /// or aborts a task just now can be the one that destroys it. This waits for that as well, and the
    /// error [counts](Stuck::tasks) such tasks if the time is over first.
    ///
    /// This also waits for two things that can block, but not longer than `limit`, and it is no error if
    /// one is left:
    ///
    /// - Whoever waited for a place, a timer or a socket of the runtime is told, by another thread. It calls
    ///   one waker after another, so one that blocks for good keeps the news from those behind it.
    ///   A waker that ends the runtime does not wait for its own thread's notifications.
    /// - The threads of the workers end. Then the destructors of their thread-local values run.
    ///
    /// On a worker of this runtime this neither waits for that worker nor reports it. It ends after
    /// the present poll. Then Ok says only that the other workers have left, because tasks can be in the
    /// hand of this one. The same holds inside of the destructor of a task that a thread outside
    /// destroys, which would wait for itself.
    pub fn shutdown(mut self, limit: Duration) -> Result<(), Stuck> {
        // Before anything else, because the first steps call wakers.
        let deadline = deadline(limit);
        self.spawner.shared().close();
        self.end(deadline)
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
        // Inside of a destructor all is cancelled already, and its own task would not end.
        if !shared.exits.destroys_here() {
            shared.drain(end);
        }
        let end = deadline(limit);
        shared.close();
        self.end(end)
    }

    /// The number of the current thread, if it is a worker of this runtime. Also inside of a `block_on`.
    fn own_worker(&self) -> Option<usize> {
        let own = sys::thread::current().id();
        let is_own = |thread: &Option<sys::thread::JoinHandle<()>>| {
            thread.as_ref().is_some_and(|it| it.thread().id() == own)
        };
        self.threads.iter().position(is_own)
    }

    /// E4: wait for all workers, and then for the tasks that threads outside have in their hands.
    fn end(&mut self, deadline: Option<Instant>) -> Result<(), Stuck> {
        // Either could wait for a task that only this thread can end.
        let is_inside = self.own_worker().is_some() || self.spawner.shared().exits.destroys_here();
        let workers = self.finish(deadline);
        let shared = self.spawner.shared();
        if workers.is_empty() {
            if is_inside {
                return Ok(());
            }
            closing::wait(shared, &shared.bell, deadline);
        }
        // The wait can end without an answer, so this decides.
        closing::account(shared, &workers).map_err(|tasks| Stuck::new(workers, tasks, shared))
    }

    /// Wait for all workers except the current thread. Returns those that are left at the deadline.
    fn finish(&mut self, deadline: Option<Instant>) -> Vec<usize> {
        let shared = self.spawner.shared();
        let own = self.own_worker();
        let others = (0..self.threads.len()).filter(|&worker| Some(worker) != own);
        let stuck = shared.exits.workers(&others.collect::<Vec<_>>(), deadline);
        let threads = self.threads.drain(..).enumerate();
        let ended = threads.filter(|(one, _)| Some(*one) != own && !stuck.contains(one));
        let ended = ended.filter_map(|(_, thread)| thread);
        #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
        let ended = {
            if !stuck.is_empty() {
                shared.lookout.stop();
                // A worker that is left can wait for a timer or a socket inside of its poll, and
                // nobody serves this queue any more. The timer goes on in that of the process, and
                // the socket reports the end.
                shared.exits.announce(shared.close_events());
            }
            // A worker still owes the last exit. A lookout callback may itself drop us.
            // It can be in such a callback for longer than the limit, and a model has none for a join.
            let lookout = self.lookout.take().filter(|thread| {
                (cfg!(not(ritsu_model)) || deadline.is_none())
                    && own.is_none()
                    && thread.thread().id() != sys::thread::current().id()
            });
            ended.chain(lookout)
        };
        closing::join(ended.collect(), deadline);
        // One of these calls can have led to the destructor that this thread is in.
        if !shared.exits.destroys_here() {
            shared.exits.calls(deadline);
        }
        stuck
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
            self.finish(None);
        }
    }
}

struct Signal(Parker, #[cfg(feature = "runtime-debug")] crate::debug::Task);
impl Wake for Signal {
    fn wake(self: std::sync::Arc<Self>) {
        #[cfg(feature = "runtime-debug")]
        self.1.wake(|| true);
        self.0.unpark();
    }
    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        #[cfg(feature = "runtime-debug")]
        self.1.wake(|| true);
        self.0.unpark();
    }
}

/// Run a future on this thread until it is ready.
///
/// Inside a task this blocks the worker. Meanwhile the thread counts as outside, so
/// that what the future starts goes to all workers in turn, and others take the tasks
/// of the blocked worker. A runtime with a single worker would wait forever for them.
#[cfg_attr(feature = "runtime-debug", track_caller)]
pub fn block_on<F: Future>(future: F) -> F::Output {
    let homes = OUTSIDE.with(|homes| homes.borrow().clone());
    enter(homes, future)
}

#[cfg_attr(feature = "runtime-debug", track_caller)]
fn enter<F: Future>(homes: Option<Homes>, future: F) -> F::Output {
    // A nested block_on parks on its signal, not the suspended local queue.
    #[cfg(not(ritsu_model))]
    let _local = crate::executor::suspend();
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
    let signal = std::sync::Arc::new(Signal(
        Parker::default(),
        #[cfg(feature = "runtime-debug")]
        crate::debug::Task::spawn(),
    ));
    #[cfg(feature = "runtime-debug")]
    let _retire = signal.1.retire_on_drop();
    let waker = Waker::from(signal.clone());
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        // A task around this gets the rest of its own units back.
        #[cfg(feature = "runtime-debug")]
        let turn = signal.1.poll();
        if let Poll::Ready(output) = budget::scoped(|| future.as_mut().poll(&mut context)) {
            #[cfg(feature = "runtime-debug")]
            turn.ready();
            return output;
        }
        #[cfg(feature = "runtime-debug")]
        turn.pending_root();
        #[cfg(feature = "runtime-debug")]
        crate::debug::event(crate::debug::Event::Park);
        signal.0.park();
    }
}
