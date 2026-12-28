//! What the workers write for each other when they sleep. Each function is one atomic
//! operation.
//!
//! All are SeqCst. The rules need that one of two workers in a race sees the other, and
//! weaker orderings do not promise this.
use crate::sys::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::SeqCst};
use std::marker::PhantomData;

/// How often a bit of `offered` was set and cleared, for the measurements. All workers read that
/// word, so each write costs the others a cache miss.
#[cfg(feature = "counters")]
pub(crate) static WRITES: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// One worker in the rules of its sleep. Made once for each, and neither cloned nor copied.
pub(crate) struct Me {
    worker: usize,
}

impl Me {
    pub(crate) fn worker(&self) -> usize {
        self.worker
    }
}

/// A task was added to the queue of this worker, which may not know it. Whoever adds one gets
/// this under the lock of the queue, and has to use it up.
#[must_use = "the worker may sleep and has to be told"]
pub(crate) struct Queued {
    worker: usize,
}

impl Queued {
    /// Only for the place that adds tasks to a queue.
    pub(crate) fn at(worker: usize) -> Self {
        Self { worker }
    }

    /// The worker itself added the task. It looks into its queue before it sleeps.
    pub(crate) fn by_itself(self) {}
}

/// The caller took the bit of this worker, so nobody else will wake it.
#[must_use = "the worker sleeps, and nobody else will wake it"]
pub(crate) struct Wake {
    worker: usize,
}

/// This worker counts as searching, and the caller is about to take its bit.
pub(crate) struct Aim {
    worker: usize,
}

/// The bit of this worker was gone already.
pub(crate) struct Missed {
    pub(crate) worker: usize,
}

/// One source or timer. Whoever holds it takes it off the count again.
#[must_use = "it stays in the count"]
pub(crate) struct Use(());

/// A source or timer was added, and maybe nobody waits for its events. Or spare work was
/// offered, and maybe nobody looks for it. Ended by the functions below that find somebody, or
/// call a sleeper.
#[must_use = "nobody may wait for the events, or look for the work"]
pub(crate) struct Attend(());

/// The movable tasks of a queue after a change. Work is spare, so others may take it, if there
/// are two or more tasks, or one that waits behind a turn that has begun. A lone task that is
/// woken during a turn is not spare yet. It is when the next turn begins.
#[must_use = "nobody may know of the spare work"]
pub(crate) struct Pile {
    worker: usize,
    spare: bool,
}

impl Pile {
    /// After tasks were added.
    pub(crate) fn grown(worker: usize, movable: usize) -> Self {
        let spare = movable >= 2;
        Self { worker, spare }
    }

    /// Behind a turn that begins now, or in the queue of a worker that is busy.
    pub(crate) fn behind(worker: usize, movable: usize) -> Self {
        let spare = movable >= 1;
        Self { worker, spare }
    }

    pub(crate) fn is_spare(&self) -> bool {
        self.spare
    }
}

/// A queue without movable tasks, as long as its lock is held.
pub(crate) struct Empty<'a> {
    worker: usize,
    lock: PhantomData<&'a mut ()>,
}

impl<'a> Empty<'a> {
    /// Only with the guard of the lock.
    pub(crate) fn seen<T>(worker: usize, _lock: &'a mut T) -> Self {
        Self {
            worker,
            lock: PhantomData,
        }
    }
}

/// The token of a parked worker was set. It may not look at the token before it is rung.
#[must_use = "the worker does not notice its token"]
pub(crate) struct Ring {
    worker: usize,
}

/// Where to ring.
#[must_use = "the worker does not notice its token"]
pub(crate) struct RingAt {
    pub(crate) worker: usize,
    /// It waits in the event queue, and not for its bell.
    pub(crate) in_queue: bool,
}

/// The worker does not sleep, or somebody else wakes it already. Only the look at its bit
/// makes this value.
pub(crate) struct Busy(());

const EMPTY: u8 = 0;
const PARKED: u8 = 1;
const NOTIFIED: u8 = 2;

/// The sleep of one worker at a place.
#[repr(align(128))]
struct Seat {
    token: AtomicU8,
    /// Whether it waits in the event queue. Written before PARKED.
    in_queue: AtomicBool,
}

/// Neighbours on one cache line would slow each other down.
#[repr(align(128))]
struct OwnLine<T>(T);

pub(crate) struct Marks {
    /// One bit for each worker that sleeps or is about to.
    asleep: AtomicU64,
    /// The sleepers without a limit.
    deep: AtomicU64,
    /// How many sleepers have a limit.
    limited: AtomicUsize,
    /// The number plus one of the sleeper that keeps its limit, or zero.
    watcher: AtomicUsize,
    /// The number plus one of the watcher while it sleeps without a limit, because all
    /// others sleep as well.
    resting: AtomicUsize,
    /// Called for spare work or for events, and not yet back.
    searching: AtomicU64,
    /// Sources and timers. Without any, nothing but a waker ends a sleep.
    used: AtomicUsize,
    /// The number plus one of the worker that waits in the event queue or looks into it.
    role: AtomicUsize,
    /// The number plus one of the worker that slept in the event queue last. A look into the
    /// queue between two turns does not count. This is a preference, and no rule depends on it.
    last_there: AtomicUsize,
    /// One bit for each queue that may have spare work. A set bit can be out of date, but none is
    /// missing. While a queue keeps its work, nobody clears its bit and so nobody has to set it.
    offered: OwnLine<AtomicU64>,
    seats: Box<[Seat]>,
}

impl Marks {
    /// No worker sleeps.
    pub(crate) fn new(workers: usize) -> (Self, Vec<Me>) {
        let marks = Self {
            asleep: AtomicU64::new(0),
            deep: AtomicU64::new(0),
            limited: AtomicUsize::new(0),
            watcher: AtomicUsize::new(0),
            resting: AtomicUsize::new(0),
            searching: AtomicU64::new(0),
            used: AtomicUsize::new(0),
            role: AtomicUsize::new(0),
            last_there: AtomicUsize::new(0),
            offered: OwnLine(AtomicU64::new(0)),
            seats: (0..workers)
                .map(|_| Seat {
                    token: AtomicU8::new(EMPTY),
                    in_queue: AtomicBool::new(false),
                })
                .collect(),
        };
        (marks, (0..workers).map(|worker| Me { worker }).collect())
    }

    pub(crate) fn set_asleep(&self, me: &mut Me) {
        self.asleep.fetch_or(1 << me.worker, SeqCst);
    }
    pub(crate) fn clear_asleep(&self, me: &mut Me) {
        self.asleep.fetch_and(!(1 << me.worker), SeqCst);
    }
    /// By the worker itself, right after its sleep.
    pub(crate) fn stay_awake(&self, me: &mut Me) {
        self.asleep.fetch_and(!(1 << me.worker), SeqCst);
    }
    /// By anyone, after a task was added.
    pub(crate) fn tell(&self, queued: Queued) -> Result<Wake, Busy> {
        self.take_asleep(queued.worker).ok_or(Busy(()))
    }
    fn take_asleep(&self, worker: usize) -> Option<Wake> {
        let was = self.asleep.fetch_and(!(1 << worker), SeqCst) & (1 << worker) != 0;
        was.then_some(Wake { worker })
    }
    pub(crate) fn asleep(&self) -> u64 {
        self.asleep.load(SeqCst)
    }
    /// Whether the bit of this worker is still set.
    pub(crate) fn sees_bit(&self, me: &mut Me) -> bool {
        self.asleep.load(SeqCst) & (1 << me.worker) != 0
    }
    pub(crate) fn are_asleep(&self, all: u64, _me: &mut Me) -> bool {
        self.asleep.load(SeqCst) == all
    }

    pub(crate) fn set_deep(&self, me: &mut Me) {
        self.deep.fetch_or(1 << me.worker, SeqCst);
    }
    pub(crate) fn clear_deep(&self, me: &mut Me) {
        self.deep.fetch_and(!(1 << me.worker), SeqCst);
    }
    pub(crate) fn deep(&self, _me: &mut Me) -> u64 {
        self.deep.load(SeqCst)
    }

    pub(crate) fn count(&self, _me: &mut Me) {
        self.limited.fetch_add(1, SeqCst);
    }
    pub(crate) fn uncount(&self, _me: &mut Me) {
        self.limited.fetch_sub(1, SeqCst);
    }
    pub(crate) fn counted(&self, _me: &mut Me) -> usize {
        self.limited.load(SeqCst)
    }
    /// Take one off if the count is still `seen`. Otherwise returns what it is.
    pub(crate) fn try_uncount(&self, seen: usize, _me: &mut Me) -> Result<usize, usize> {
        self.limited
            .compare_exchange(seen, seen - 1, SeqCst, SeqCst)
    }

    pub(crate) fn is_watched(&self, _me: &mut Me) -> bool {
        self.watcher.load(SeqCst) != 0
    }
    pub(crate) fn try_watch(&self, me: &mut Me) -> bool {
        self.watcher
            .compare_exchange(0, me.worker + 1, SeqCst, SeqCst)
            .is_ok()
    }
    pub(crate) fn end_watch(&self, _me: &mut Me) {
        self.watcher.store(0, SeqCst);
    }

    pub(crate) fn set_resting(&self, me: &mut Me) {
        self.resting.store(me.worker + 1, SeqCst);
    }
    pub(crate) fn clear_resting(&self, _me: &mut Me) {
        self.resting.store(0, SeqCst);
    }
    pub(crate) fn is_resting(&self, _me: &mut Me) -> bool {
        self.resting.load(SeqCst) != 0
    }
    pub(crate) fn take_resting(&self, _me: &mut Me) -> Option<usize> {
        self.resting.swap(0, SeqCst).checked_sub(1)
    }

    // Functions with `by` end it if they show that nobody has to be called for events.

    pub(crate) fn is_used(&self, by: &mut Option<Attend>) -> bool {
        let used = self.used.load(SeqCst) != 0;
        end_if(!used, by);
        used
    }
    pub(crate) fn is_waited_for(&self, by: &mut Option<Attend>) -> bool {
        let waits = self.role.load(SeqCst) != 0;
        end_if(waits, by);
        waits
    }
    /// If not, then somebody who is awake sees the new source when it parks.
    pub(crate) fn is_all_asleep(&self, all: u64, by: &mut Option<Attend>) -> bool {
        let sleep = self.asleep.load(SeqCst) == all;
        end_if(!sleep, by);
        sleep
    }
    pub(crate) fn is_searched(&self, by: &mut Option<Attend>) -> bool {
        let searches = self.searching.load(SeqCst) != 0;
        end_if(searches, by);
        searches
    }
    pub(crate) fn sleepers(&self, by: &mut Option<Attend>) -> u64 {
        let asleep = self.asleep.load(SeqCst);
        end_if(asleep == 0, by);
        asleep
    }
    /// Ends the pile if its bit is set.
    pub(crate) fn see_offer(&self, pile: Pile) -> Result<Attend, Pile> {
        if self.offered.0.load(SeqCst) & (1 << pile.worker) == 0 {
            return Err(pile);
        }
        Ok(Attend(()))
    }
    pub(crate) fn offer(&self, pile: Pile) -> Attend {
        self.offered.0.fetch_or(1 << pile.worker, SeqCst);
        #[cfg(feature = "counters")]
        WRITES[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Attend(())
    }
    pub(crate) fn is_offered(&self, empty: &Empty<'_>) -> bool {
        self.offered.0.load(SeqCst) & (1 << empty.worker) != 0
    }
    pub(crate) fn withdraw(&self, empty: Empty<'_>) {
        self.offered.0.fetch_and(!(1 << empty.worker), SeqCst);
        #[cfg(feature = "counters")]
        WRITES[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    /// The bits of all others.
    pub(crate) fn offers(&self, me: &mut Me) -> u64 {
        self.offered.0.load(SeqCst) & !(1 << me.worker)
    }
    pub(crate) fn aim(&self, worker: usize) -> Aim {
        self.searching.fetch_or(1 << worker, SeqCst);
        Aim { worker }
    }
    pub(crate) fn hit(&self, aim: Aim, by: &mut Option<Attend>) -> Result<Wake, Missed> {
        let wake = self.take_asleep(aim.worker);
        end_if(wake.is_some(), by);
        wake.ok_or(Missed { worker: aim.worker })
    }
    pub(crate) fn stop_search(&self, worker: usize) {
        self.searching.fetch_and(!(1 << worker), SeqCst);
    }
    /// The worker itself is back.
    pub(crate) fn is_searching(&self, me: &mut Me) -> bool {
        self.searching.load(SeqCst) & (1 << me.worker) != 0
    }
    pub(crate) fn clear_searching(&self, me: &mut Me) {
        self.searching.fetch_and(!(1 << me.worker), SeqCst);
    }

    pub(crate) fn add(&self) -> (Use, Attend) {
        self.used.fetch_add(1, SeqCst);
        (Use(()), Attend(()))
    }
    pub(crate) fn remove(&self, _one: Use) {
        self.used.fetch_sub(1, SeqCst);
    }
    pub(crate) fn has_use(&self, _me: &mut Me) -> bool {
        self.used.load(SeqCst) != 0
    }
    pub(crate) fn is_taken(&self, _me: &mut Me) -> bool {
        self.role.load(SeqCst) != 0
    }
    pub(crate) fn was_there(&self, me: &mut Me) -> bool {
        self.last_there.load(SeqCst) == me.worker + 1
    }
    pub(crate) fn is_there(&self, me: &mut Me) {
        self.last_there.store(me.worker + 1, SeqCst);
    }
    /// Before the role is taken. If not, then somebody else decides about it later.
    pub(crate) fn do_all_sleep(&self, all: u64, _me: &mut Me) -> bool {
        self.asleep.load(SeqCst) == all
    }
    pub(crate) fn try_role(&self, me: &mut Me) -> bool {
        self.role
            .compare_exchange(0, me.worker + 1, SeqCst, SeqCst)
            .is_ok()
    }
    pub(crate) fn end_role(&self, _me: &mut Me) {
        self.role.store(0, SeqCst);
    }
    pub(crate) fn waiter(&self) -> usize {
        self.role.load(SeqCst)
    }

    // The token. A waker sets it, and only the one that replaces PARKED has to ring.

    pub(crate) fn make_bed(&self, me: &mut Me, in_queue: bool) {
        self.seats[me.worker].in_queue.store(in_queue, SeqCst);
    }
    /// Fails if the token is set already.
    pub(crate) fn try_park(&self, me: &mut Me) -> bool {
        self.seats[me.worker]
            .token
            .compare_exchange(EMPTY, PARKED, SeqCst, SeqCst)
            .is_ok()
    }
    /// Whether the token is not set yet.
    pub(crate) fn is_parked(&self, worker: usize) -> bool {
        self.seats[worker].token.load(SeqCst) == PARKED
    }
    /// Returns whether it was set.
    pub(crate) fn take_token(&self, me: &mut Me) -> bool {
        self.seats[me.worker].token.swap(EMPTY, SeqCst) == NOTIFIED
    }
    fn set_token(&self, worker: usize) -> Option<Ring> {
        let was_parked = self.seats[worker].token.swap(NOTIFIED, SeqCst) == PARKED;
        was_parked.then_some(Ring { worker })
    }
    /// By the one who took the bit.
    pub(crate) fn wake(&self, wake: Wake) -> Option<Ring> {
        self.set_token(wake.worker)
    }
    /// By a worker that hands a duty on.
    pub(crate) fn relieve(&self, _me: &mut Me, sleeper: usize) -> Option<Ring> {
        self.set_token(sleeper)
    }
    /// By anyone for another reason.
    pub(crate) fn notify(&self, worker: usize) -> Option<Ring> {
        self.set_token(worker)
    }
    pub(crate) fn find(&self, ring: Ring) -> RingAt {
        RingAt {
            worker: ring.worker,
            in_queue: self.seats[ring.worker].in_queue.load(SeqCst),
        }
    }

    #[cfg(any(ritsu_model, feature = "diagnostics"))]
    pub(crate) fn describe_seat(&self, worker: usize) -> String {
        let seat = &self.seats[worker];
        format!("{:?} in queue {:?}", seat.token, seat.in_queue)
    }

    /// Each value is read on its own, so they do not belong to one moment.
    #[cfg(any(ritsu_model, feature = "diagnostics"))]
    pub(crate) fn describe(&self) -> String {
        format!(
            "asleep {:?} searching {:?} limited {:?} deep {:?} watcher {:?} resting {:?} used {:?} role {:?} offered {:?}",
            self.asleep, self.searching, self.limited, self.deep, self.watcher, self.resting, self.used, self.role,
            self.offered.0
        )
    }
}

fn end_if(ended: bool, by: &mut Option<Attend>) {
    if ended {
        *by = None;
    }
}
