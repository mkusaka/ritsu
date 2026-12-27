//! Workers with a queue each, whose tasks can move.
//!
//! | Rule | Where |
//! | --- | --- |
//! | A worker takes tasks from the front of its own queue, movable and pinned ones in turn | `Queue::pop` |
//! | A wake or spawn on a worker stays there. One from outside goes to the workers in turn | `Shared::schedule` |
//! | A task that waits behind another one is spare. Only spare work wakes a sleeper | `Queue::spare` |
//! | A worker without work takes half of the movable tasks of another one | `Shared::steal` |
//! | A worker that sleeps or wakes up looks at the others once in a millisecond and takes any waiting task. A busy one helps a worker that is in the same turn as at the last look | `Shared::patrol` |
//! | No thread holds two queue locks, and none runs code of a user | everywhere |
//!
//! A worker that ends hands everything over first. See `Shared::retire`.
use crate::{
    driver::{Driver, Scratch},
    idle::Idle,
    park::Parker,
    scope::Limit,
    slab::Slab,
    sys::{
        self,
        sync::{
            atomic::{
                AtomicBool, AtomicU32, AtomicU64, AtomicUsize,
                Ordering::{Relaxed, SeqCst},
            },
            Arc, Condvar, Mutex, MutexGuard,
        },
    },
    task::{self, Handle, JoinError, Reference, Runnable, Schedule},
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

/// Tasks taken from another worker at once. Half of its queue, without a smaller limit: a
/// worker with a short queue serves new events before the old ones of the other.
const HAUL: usize = usize::MAX;
/// Events taken from the kernel at once.
const BATCH: usize = 128;
/// Turns after which a worker without sockets and timers reads the clock.
const READ_CLOCK: u32 = 32;
/// A busy worker looks for events after this many turns or this time, whichever is
/// first. The time matters for long turns: 64 of 100 µs each would take 6.4 ms.
const LOOK_AT_EVENTS: u32 = 64;
const LOOK_AFTER: Duration = Duration::from_micros(50);
/// Every worker looks at the others once in this time, also from its sleep.
const WATCH: Duration = Duration::from_millis(1);
/// A worker that leaves the event queue wakes nobody to wait there. It is usually back
/// soon. If more than one task became ready, the spare ones call a sleeper, which ends up
/// in the queue. If the worker stays away, a sleeper whose limit ends takes the role.
const LAZY_ROLE: bool = cfg!(feature = "lazy-role");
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
}

#[cfg(feature = "counters")]
static COUNTS: [std::sync::atomic::AtomicU64; 8] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 8];

#[inline(always)]
fn count(_what: Count, _by: usize) {
    #[cfg(feature = "counters")]
    COUNTS[_what as usize].fetch_add(_by as u64, std::sync::atomic::Ordering::Relaxed);
}

/// Everything counted so far in this process.
#[cfg(feature = "counters")]
pub fn counts() -> [(&'static str, u64); 8] {
    let names = [
        "calls",
        "moves",
        "handovers",
        "sleeps",
        "looks",
        "relieved",
        "reads",
        "limits",
    ];
    std::array::from_fn(|at| {
        let value = COUNTS[at].load(std::sync::atomic::Ordering::Relaxed);
        (names[at], value)
    })
}

/// What each task knows about the runtime.
pub(crate) struct Header {
    home: Arc<Home>,
    /// Its place in the list of its home. Written once, before anyone else has the
    /// task.
    slot: AtomicU32,
    pinned: bool,
    /// None costs one branch wherever it matters.
    limit: Option<std::sync::Arc<Limit>>,
}

/// The worker that lists a task. A task keeps one of these and not the runtime
/// itself, so that spawning on two workers does not share a counter.
pub(crate) struct Home {
    pub(crate) worker: usize,
    pub(crate) shared: Arc<Shared>,
}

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
    live: Slab<Reference<Header>>,
    /// No spawn is accepted any more.
    closing: bool,
    /// The worker has ended. Nothing can be queued any more.
    closed: bool,
}

// Neighbours on one cache line would slow each other down.
#[repr(align(128))]
struct Worker {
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
    pub(crate) driver: Driver,
    idle: Idle,
    /// The next worker for a task from outside.
    turn: AtomicUsize,
    closing: AtomicBool,
    /// A sleeper wakes up now and then to look for stuck workers.
    watch: Option<Duration>,
    haul: usize,
    batch: usize,
    level: bool,
    /// The number plus one of the sleeper that keeps its limit, or zero.
    watcher: AtomicUsize,
    /// How many sleepers have a limit.
    limited: AtomicUsize,
    /// The sleepers without a limit.
    deep: AtomicU64,
    /// The number plus one of the watcher while it sleeps without a limit, because all
    /// others sleep as well.
    resting: AtomicUsize,
    ended: Mutex<Vec<usize>>,
    end: Condvar,
}

/// All workers of a runtime. Loom has no `Arc` of a slice.
type Homes = std::sync::Arc<[Arc<Home>]>;

/// What a worker keeps for itself.
struct Own {
    me: usize,
    /// The turns of the others at the last look.
    seen: Vec<Option<u32>>,
    /// When to look again.
    patrol: Instant,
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
    home: Arc<Home>,
    homes: Homes,
    /// A task of this worker that has ended. Its place in the list is cleared with
    /// the next use of the lock.
    ended: Cell<Option<u32>>,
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
    }
}
use local::{CURRENT, OUTSIDE};

// None outside of a worker, and while the thread ends.
fn current() -> Option<Rc<Current>> {
    CURRENT
        .try_with(|current| current.borrow().clone())
        .ok()
        .flatten()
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

    fn push(&mut self, task: Runnable<Header>) {
        if task.header().pinned {
            self.pinned.push_back(task);
        } else {
            self.movable.push_back(task);
        }
    }

    /// A task that was woken by this worker.
    fn push_woken(&mut self, task: Runnable<Header>) {
        #[cfg(feature = "wake-slot")]
        if !task.header().pinned {
            if let Some(before) = self.latest.replace(task) {
                self.movable.push_back(before);
            }
            return;
        }
        self.push(task);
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

    fn forget(&mut self, slot: u32) -> Option<Reference<Header>> {
        self.live.remove(slot)
    }
}

/// The lock of a queue. The hints are written when it is released.
struct Locked<'a> {
    queue: MutexGuard<'a, Queue>,
    worker: &'a Worker,
}
impl Locked<'_> {
    /// Whether another worker could take something without taking the only task.
    fn spare(&self) -> bool {
        self.queue.movable() > 0 && self.queue.len() + self.worker.pinned.load(Relaxed) > 1
    }
}
impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.worker.movable.store(self.queue.movable(), Relaxed);
        self.worker.queued.store(self.queue.len(), Relaxed);
    }
}

impl Worker {
    fn new() -> Self {
        Self {
            queue: Mutex::default(),
            turns: AtomicU32::new(0),
            movable: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            pinned: AtomicUsize::new(0),
        }
    }

    fn lock(&self) -> Locked<'_> {
        Locked {
            // No code of a user runs under the lock, so it is never poisoned.
            queue: self.queue.lock().unwrap(),
            worker: self,
        }
    }
}

impl Schedule for Header {
    fn schedule(task: Runnable<Self>) {
        // The clone keeps the runtime alive, because the task can end meanwhile.
        let home = task.header().home.clone();
        home.shared.schedule(task);
    }

    fn finished(&self) {
        if let Some(limit) = &self.limit {
            limit.give_back();
        }
        let place = self.slot.load(Relaxed);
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
                self.home.forget(before);
                return;
            }
        }
        self.home.forget(place);
    }
}

impl Home {
    fn forget(&self, place: u32) {
        let worker = &self.shared.workers[self.worker];
        // The reference is dropped after the lock.
        let _reference = worker.lock().queue.forget(place);
    }
}

impl Shared {
    fn schedule(&self, task: Runnable<Header>) {
        let current = current().filter(|current| std::ptr::eq(&*current.home.shared, self));
        let here = current.as_ref().map(|current| current.home.worker);
        if task.header().pinned {
            let home = task.header().home.worker;
            if let Some(current) = current.filter(|_| here == Some(home)) {
                current.push_pinned(task);
                return;
            }
            if self.offer(home, task).is_err() {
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
        locked.queue.push_woken(task);
        let spare = locked.spare();
        drop(locked);
        if spare {
            self.call();
        }
    }

    /// Give a task from outside to the workers in turn.
    fn distribute(&self, mut task: Runnable<Header>) {
        let count = self.workers.len();
        let start = self.turn.fetch_add(1, Relaxed);
        for offset in 0..count {
            match self.offer(start.wrapping_add(offset) % count, task) {
                Ok(()) => return,
                Err(back) => task = back,
            }
        }
        // All workers have ended. This thread holds the right and destroys the future.
        drop(task);
    }

    /// Queue a task at a worker that is not the current one.
    fn offer(&self, worker: usize, task: Runnable<Header>) -> Result<(), Runnable<Header>> {
        let mut locked = self.workers[worker].lock();
        if locked.queue.closed {
            return Err(task);
        }
        let pinned = task.header().pinned;
        locked.queue.push(task);
        drop(locked);
        if self.idle.leave(worker) {
            self.driver.unpark(worker);
        } else if !pinned {
            // The worker is busy, and nobody knows for how long.
            self.call();
        }
        Ok(())
    }

    /// Wake one sleeper to look for spare work, unless one is looking already.
    fn call(&self) {
        if let Some(worker) = self.idle.call() {
            count(Count::Calls, 1);
            self.driver.unpark(worker);
        }
    }

    /// Take tasks from another worker. `last` also takes its only one.
    fn steal(&self, thief: usize, victim: usize, last: bool) -> bool {
        let mut locked = self.workers[victim].lock();
        if !(locked.spare() || last && locked.queue.movable() > 0) {
            return false;
        }
        let taken = locked.queue.take_half(self.haul);
        drop(locked);
        count(Count::Moves, taken.len());
        let mut own = self.workers[thief].lock();
        // Only a worker that still runs steals, so the queue is open.
        own.queue.movable.extend(taken);
        true
    }

    fn others(&self, me: usize) -> impl Iterator<Item = usize> {
        let count = self.workers.len();
        (1..count).map(move |offset| (me + offset) % count)
    }

    fn search(&self, me: usize) -> bool {
        self.others(me).any(|peer| {
            let worker = &self.workers[peer];
            let hint = worker.movable.load(Relaxed) > 0
                && worker.queued.load(Relaxed) + worker.pinned.load(Relaxed) > 1;
            hint && self.steal(me, peer, false)
        })
    }

    /// Look at the others. An idle worker looks at all of them and takes any task that
    /// waits, so that none waits longer than the time between two looks. Only one sleeper
    /// does this, see `watch`.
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
        own.patrol = now + watch;
        count(Count::Looks, 1);
        for peer in self.others(own.me) {
            if self.idle.is_asleep(peer) {
                continue;
            }
            count(Count::Reads, 1);
            let turns = self.workers[peer].turns.load(Relaxed);
            let before = own.seen[peer].replace(turns);
            let stuck = before == Some(turns);
            if stuck || idle {
                self.steal(own.me, peer, true);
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
            self.workers[me].lock().queue.movable.extend(taken);
        }
    }

    fn has_work(&self, me: usize) -> bool {
        let worker = &self.workers[me];
        // Events end a sleep anyway, so the first part is a second safeguard.
        worker.pinned.load(Relaxed) > 0 || worker.lock().queue.len() > 0
    }

    /// Find a sleeper that waits for events, if nobody does and there can be some.
    pub(crate) fn attend(&self) {
        if self.driver.needs_waiter() {
            count(Count::Handovers, 1);
            self.call();
        }
    }

    fn park(&self, own: &mut Own, deadline: Option<Instant>) -> bool {
        let me = own.me;
        count(Count::Sleeps, 1);
        self.driver.park(me, deadline, &mut own.scratch, || {
            // The wakes of the events must not call this worker.
            self.idle.leave(me);
            if !LAZY_ROLE || self.watch.is_none() {
                self.attend();
            }
        })
    }

    /// Sleep until there may be something to do.
    fn sleep(&self, own: &mut Own) {
        let me = own.me;
        self.idle.enter(me);
        // Everything queued before the bit was visible is seen here.
        let found = self.closing.load(SeqCst)
            || self.has_work(me)
            || self.others(me).any(|peer| {
                let locked = self.workers[peer].lock();
                locked.spare()
            });
        if !found {
            if self.watch.is_some() {
                self.watch(own);
            } else {
                self.park(own, None);
            }
        }
        self.idle.leave(me);
        if self.resting.load(SeqCst) != 0 {
            let resting = self.resting.swap(0, SeqCst);
            if resting != 0 {
                self.driver.unpark(resting - 1);
            }
        }
        // Also after finding work at once, as in proofs/watch.rs.
        if self.watch.is_some() && self.limited.load(SeqCst) == 0 {
            let deep = self.deep.load(SeqCst);
            if deep != 0 {
                count(Count::Relieved, 1);
                self.driver.unpark(deep.trailing_zeros() as usize);
            }
        }
    }

    /// Sleep so that a worker with a long turn is noticed. **While a worker is awake, at
    /// least one sleeper has a limit, or somebody is about to give one a limit:**
    ///
    /// 1. One sleeper is the watcher. It looks at the others whenever its limit ends and
    ///    keeps that duty until it finds work. All others sleep without a limit.
    /// 2. Without a watcher a sleeper has a limit. If nothing came until then, it becomes the
    ///    watcher, unless somebody else has.
    /// 3. Whoever leaves its sleep and finds that nobody has a limit wakes a sleeper, which
    ///    starts at 2. That includes a worker that was woken for this and found work.
    /// 4. The watcher needs no limit while all sleep. The first one to leave wakes it.
    ///
    /// Each number or bit is written before the other side is read, so that one of two
    /// workers in a race sees the other. `proofs/watch.rs` checks the rules for any number
    /// of workers.
    fn watch(&self, own: &mut Own) {
        let me = own.me;
        // Being woken to look is no reason to leave. Work, a call and the end are.
        let over = |own: &Own| {
            self.has_work(own.me) || !self.idle.is_asleep(own.me) || self.closing.load(SeqCst)
        };
        let mut watches = false;
        let mut quiet = false;
        loop {
            // Neither counted nor the watcher here.
            if self.watcher.load(SeqCst) != 0 {
                self.deep.fetch_or(1 << me, SeqCst);
                // A watcher that leaves clears its number and then looks at the bits.
                let watched = self.watcher.load(SeqCst) != 0;
                if watched {
                    self.park(own, None);
                }
                self.deep.fetch_and(!(1 << me), SeqCst);
                if watched && over(own) {
                    return;
                }
                continue;
            }
            self.limited.fetch_add(1, SeqCst);
            loop {
                if self.wait_or_patrol(own) {
                    if watches {
                        self.watcher.store(0, SeqCst);
                    }
                    self.limited.fetch_sub(1, SeqCst);
                    return;
                }
                watches = watches
                    || self
                        .watcher
                        .compare_exchange(0, me + 1, SeqCst, SeqCst)
                        .is_ok();
                if !watches {
                    self.deep.fetch_or(1 << me, SeqCst);
                    let left = self.leave_unless_last();
                    if left {
                        self.park(own, None);
                    }
                    self.deep.fetch_and(!(1 << me), SeqCst);
                    if left {
                        if over(own) {
                            return;
                        }
                        break;
                    }
                    continue;
                }
                // Two looks in a row, so that rare requests do not wake the watcher each time.
                let before = std::mem::replace(&mut quiet, self.idle.all_asleep());
                if before && quiet {
                    self.resting.store(me + 1, SeqCst);
                    // Whoever wakes up after this look sees that we rest.
                    if self.idle.all_asleep() {
                        self.park(own, None);
                    }
                    self.resting.store(0, SeqCst);
                    quiet = false;
                    if over(own) {
                        self.watcher.store(0, SeqCst);
                        self.limited.fetch_sub(1, SeqCst);
                        return;
                    }
                }
            }
        }
    }

    /// Give up the limit unless nobody else has one. This has to be one step: if the count
    /// were too low for a moment, two sleepers could both take themselves for the last.
    fn leave_unless_last(&self) -> bool {
        let mut count = self.limited.load(SeqCst);
        while count > 1 {
            match self
                .limited
                .compare_exchange(count, count - 1, SeqCst, SeqCst)
            {
                Ok(_) => return true,
                Err(now) => count = now,
            }
        }
        false
    }

    /// Sleep until the next look at the others is due, and take it. Returns whether the
    /// sleep is over.
    fn wait_or_patrol(&self, own: &mut Own) -> bool {
        let deadline = Some(own.patrol);
        if self.park(own, deadline) || self.has_work(own.me) || !self.idle.is_asleep(own.me) {
            return true;
        }
        count(Count::Limits, 1);
        self.patrol(own, sys::time::now(), true)
    }

    /// One worker, until the runtime closes.
    fn work(&self, current: &Current, own: &mut Own) {
        let me = own.me;
        let worker = &self.workers[me];
        let mut again = None;
        let mut pinned_turn = false;
        let mut turn = 0u32;
        let (mut turns, mut looked) = (0, sys::time::now());
        while !self.closing.load(Relaxed) {
            turn = turn.wrapping_add(1);
            worker.turns.store(turn, Relaxed);
            turns += 1;
            let used = self.driver.is_used();
            if used || turn.is_multiple_of(READ_CLOCK) {
                let now = sys::time::now();
                if used && (turns >= LOOK_AT_EVENTS || now.duration_since(looked) >= LOOK_AFTER) {
                    (turns, looked) = (0, now);
                    self.driver.look(me, &mut own.scratch);
                }
                if now >= own.patrol {
                    self.patrol(own, now, false);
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
            let mut spare = worker.movable.load(Relaxed) > 0;
            if next.is_none() || again.is_some() {
                // Declared before the lock, so dropped after it: a value may be in there.
                let _reference;
                let mut locked = worker.lock();
                let ended = current.ended.take();
                _reference = ended.and_then(|place| locked.queue.forget(place));
                if let Some(task) = again.take() {
                    locked.queue.push(task);
                }
                if next.is_none() {
                    next = locked.queue.pop();
                }
                // What is left waits behind the next task.
                spare = locked.queue.movable() > 0;
            }
            if next.is_none() {
                next = current.pop_pinned();
            }
            let spare = spare && next.is_some();
            let Some(task) = next else {
                if !self.search(me) {
                    self.sleep(own);
                    // The sleep was a look as well.
                    (turns, looked) = (0, sys::time::now());
                    if looked >= own.patrol {
                        self.patrol(own, looked, true);
                    }
                }
                continue;
            };
            self.idle.found(me);
            if spare {
                self.call();
            }
            if task.header().limit.is_some() {
                again = run_limited(current, task);
            } else {
                again = task.run();
            }
        }
        drop(again);
    }

    /// End a worker. Its tasks are destroyed, here or by whoever runs them. It stays
    /// until its queue is empty and no pinned task is left, because nobody else may
    /// destroy those. From then on others refuse to queue anything here.
    fn retire(&self, current: &Current, own: &mut Own) {
        let me = own.me;
        let worker = &self.workers[me];
        self.idle.found(me);
        let mut locked = worker.lock();
        locked.queue.closing = true;
        let live: Vec<_> = locked.queue.live.iter().cloned().collect();
        drop(locked);
        live.into_iter().for_each(Reference::abort);
        let live: Vec<_> = current.pinned_live.borrow().iter().cloned().collect();
        live.into_iter().for_each(Reference::abort);
        loop {
            worker
                .turns
                .store(worker.turns.load(Relaxed).wrapping_add(1), Relaxed);
            let mut locked = worker.lock();
            let ended = current.ended.take();
            let _reference = ended.and_then(|place| locked.queue.forget(place));
            let next = current.pop_pinned().or_else(|| locked.queue.pop());
            let done = next.is_none() && current.pinned_count.get() == 0;
            locked.queue.closed = done;
            drop(locked);
            match next {
                // Every task was aborted. One from another worker may still be polled.
                Some(task) => drop(task),
                None if done => break,
                None => {
                    self.idle.enter(me);
                    if !self.has_work(me) {
                        self.park(own, None);
                    }
                    self.idle.leave(me);
                }
            }
        }
        let last = {
            let mut ended = self.ended.lock().unwrap();
            ended.push(me);
            ended.len() == self.workers.len()
        };
        if last {
            self.driver.close();
        }
        self.end.notify_all();
    }

    fn close(&self) {
        self.closing.store(true, SeqCst);
        for worker in 0..self.workers.len() {
            self.driver.unpark(worker);
        }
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
        let mut text = format!(
            "limited {:?} deep {:?} resting {:?} idle {}",
            shared.limited,
            shared.deep,
            shared.resting,
            shared.idle.describe()
        );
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
    /// something else. After the shutdown it is cancelled at once.
    pub fn spawn<F>(&self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let shared = self.shared();
        let current = current().filter(|current| std::ptr::eq(&*current.home.shared, shared));
        let Some(current) = current else {
            return self.start(future, self.next_home(), false, None);
        };
        let limit = current.limit.borrow().clone();
        if limit.as_ref().is_some_and(|limit| !limit.take()) {
            return Handle::refused(JoinError::Full);
        }
        self.start(future, &current.home, true, limit)
    }

    fn next_home(&self) -> &Arc<Home> {
        let next = self.shared().turn.fetch_add(1, Relaxed) % self.0.len();
        &self.0[next]
    }

    /// Start a task whose place in its scope is already taken.
    pub(crate) fn spawn_charged<F>(
        &self,
        future: F,
        limit: std::sync::Arc<Limit>,
    ) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let current = current();
        let here = current
            .as_ref()
            .filter(|current| std::ptr::eq(&*current.home.shared, self.shared()));
        let home = here.map_or_else(|| self.next_home(), |current| &current.home);
        self.start(future, home, here.is_some(), Some(limit))
    }

    fn start<F>(
        &self,
        future: F,
        home: &Arc<Home>,
        here: bool,
        limit: Option<std::sync::Arc<Limit>>,
    ) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let shared = self.shared();
        let header = Header {
            home: home.clone(),
            slot: AtomicU32::new(0),
            pinned: false,
            limit,
        };
        let (task, handle) = task::new(future, header);
        let reference = task.reference();
        let worker = &shared.workers[home.worker];
        let mut locked = worker.lock();
        if locked.queue.closing {
            drop(locked);
            drop(task);
            return handle;
        }
        let slot = locked.queue.live.insert(reference);
        task.header().slot.store(slot, Relaxed);
        locked.queue.push(task);
        let spare = locked.spare();
        drop(locked);
        if here {
            if spare {
                shared.call();
            }
        } else if shared.idle.leave(home.worker) {
            shared.driver.unpark(home.worker);
        } else {
            shared.call();
        }
        handle
    }
}

/// Start a pinned task on the current worker.
pub(crate) fn start_pinned<F>(future: F) -> Handle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let current = current().expect("spawn_local needs a worker");
    let limit = current.limit.borrow().clone();
    if limit.as_ref().is_some_and(|limit| !limit.take()) {
        return Handle::refused(JoinError::Full);
    }
    let header = Header {
        home: current.home.clone(),
        slot: AtomicU32::new(0),
        pinned: true,
        limit,
    };
    let (task, handle) = task::new(future, header);
    // During the end of the worker as well. It destroys what is queued.
    current.list_pinned(&task);
    current.push_pinned(task);
    handle
}

/// Workers that did not end in time. Each is in a poll or a destructor.
#[derive(Debug, PartialEq, Eq)]
pub struct Stuck {
    /// Their numbers.
    pub workers: Vec<usize>,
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
    level: bool,
}

impl Builder {
    /// A runtime with this many threads, at most 64.
    pub fn new(workers: usize) -> Self {
        Self {
            workers,
            watch: Some(WATCH),
            haul: HAUL,
            batch: BATCH,
            level: false,
        }
    }

    /// How often a worker looks at the others, 1 ms by default. Tests use None, so that it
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

    /// Whether busy workers even out their queues. For experiments.
    pub fn level(mut self, level: bool) -> Self {
        self.level = level;
        self
    }

    /// Start the threads.
    pub fn build(self) -> io::Result<Runtime> {
        let shared = Arc::new(Shared {
            workers: (0..self.workers).map(|_| Worker::new()).collect(),
            driver: Driver::new(self.workers)?,
            idle: Idle::new(self.workers),
            turn: AtomicUsize::new(0),
            closing: AtomicBool::new(false),
            watch: self.watch,
            haul: self.haul,
            batch: self.batch,
            level: self.level,
            watcher: AtomicUsize::new(0),
            limited: AtomicUsize::new(0),
            deep: AtomicU64::new(0),
            resting: AtomicUsize::new(0),
            ended: Mutex::default(),
            end: Condvar::new(),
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
        for home in homes.iter() {
            let current = (home.clone(), homes.clone());
            let name = format!("ritsu-proto-{}", home.worker);
            let thread = sys::thread::Builder::new()
                .name(name)
                .spawn(move || run_worker(current.0, current.1));
            // An error drops the runtime, which ends the threads before this one.
            runtime.threads.push(Some(thread?));
        }
        Ok(runtime)
    }
}

fn run_worker(home: Arc<Home>, homes: Homes) {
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
    let current = Rc::new(Current {
        pinned: RefCell::default(),
        pinned_live: RefCell::default(),
        pinned_count: Cell::new(0),
        home,
        homes,
        ended: Cell::new(None),
        limit: RefCell::new(None),
    });
    CURRENT.with(|slot| *slot.borrow_mut() = Some(current.clone()));
    let shared = current.home.shared.clone();
    let mut own = Own {
        me: current.home.worker,
        seen: vec![None; shared.workers.len()],
        patrol: sys::time::now(),
        scratch: Scratch::new(shared.batch),
    };
    shared.work(&current, &mut own);
    shared.retire(&current, &mut own);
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

    /// Cancel all tasks and wait for the workers for at most this time. A worker that
    /// is still inside code of a user is reported, and its thread is left alone.
    pub fn shutdown(mut self, limit: Duration) -> Result<(), Stuck> {
        self.end(Some(limit))
    }

    fn end(&mut self, limit: Option<Duration>) -> Result<(), Stuck> {
        let shared = self.spawner.shared();
        shared.close();
        if let Some(current) = current() {
            if std::ptr::eq(&*current.home.shared, shared) {
                // A worker cannot wait for itself. All of them end once this task returns.
                self.threads.clear();
                let workers = vec![current.home.worker];
                return Err(Stuck { workers });
            }
        }
        let started = self.threads.len();
        let deadline = limit.map(|limit| Instant::now() + limit);
        let mut ended = shared.ended.lock().unwrap();
        while ended.len() < started {
            let Some(deadline) = deadline else {
                ended = shared.end.wait(ended).unwrap();
                continue;
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            ended = shared.end.wait_timeout(ended, left).unwrap().0;
        }
        let ended = ended.clone();
        let mut stuck = Stuck { workers: vec![] };
        for (worker, thread) in self.threads.drain(..).enumerate() {
            let Some(thread) = thread else { continue };
            if ended.contains(&worker) {
                let _ = thread.join();
            } else {
                stuck.workers.push(worker);
            }
        }
        if stuck.workers.is_empty() {
            Ok(())
        } else {
            Err(stuck)
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            let _ = self.end(None);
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
    struct Outside(Option<Rc<Current>>, Option<Homes>);
    impl Drop for Outside {
        fn drop(&mut self) {
            CURRENT.with(|slot| *slot.borrow_mut() = self.0.take());
            OUTSIDE.with(|slot| *slot.borrow_mut() = self.1.take());
        }
    }
    let current = CURRENT.with(|slot| slot.borrow_mut().take());
    let homes = homes.or_else(|| current.as_ref().map(|current| current.homes.clone()));
    let before = OUTSIDE.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), homes));
    let _outside = Outside(current, before);
    let signal = std::sync::Arc::new(Signal(Parker::default()));
    let waker = Waker::from(signal.clone());
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        signal.0.park();
    }
}
