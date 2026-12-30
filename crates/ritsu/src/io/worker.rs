//! Readiness polled by the thread that runs the tasks. docs/driver.md has the
//! design and the invariants that the comments here refer to.
pub(super) use super::time::deadlines::Store;
use super::{
    driver::{Alarm, Events, Key, Reactor},
    parker::{Rest, Token},
    readiness::Interest,
};
use std::{
    cell::RefCell,
    io,
    os::fd::BorrowedFd,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex, Weak,
    },
    time::{Duration, Instant},
};

#[path = "plain.rs"]
mod plain;
use plain::Plain;

/// Look at the end of a turn if the last look is at least this old. A look
/// costs about a microsecond, so looks take a few percent of the time at most,
/// however many idle sockets there are.
const PATIENCE: Duration = Duration::from_micros(50);
/// A second bound in turns, which needs no clock. Turns are rarely so short
/// that it comes first.
const TURNS: u8 = 255;
/// How often the reactor thread looks for stuck owners.
const CHECK: Duration = Duration::from_millis(10);
/// Batches the reactor thread takes from a stuck owner at once.
const RELIEF: usize = 16;

thread_local! {
    // The queue attended by this thread.
    static CURRENT: RefCell<Option<Arc<Reactor>>> = const { RefCell::new(None) };
}

/// The queue that this thread attends, unless it has failed.
pub(super) fn current() -> Option<Arc<Reactor>> {
    CURRENT
        .try_with(|slot| slot.borrow().clone())
        .ok()
        .flatten()
        .filter(|queue| !queue.failed())
}

/// The timers of the owner that this thread is, as in [current].
pub(super) fn deadlines() -> Option<Arc<Store>> {
    CURRENT
        .try_with(|slot| {
            let slot = slot.borrow();
            let queue = slot.as_ref().filter(|queue| !queue.failed());
            queue.map(|queue| queue.deadlines.clone())
        })
        .ok()
        .flatten()
}

fn address(queue: &Arc<Reactor>) -> usize {
    Arc::as_ptr(queue) as usize
}

/// Wakes an owner. Holding it does not keep the owner's queue open.
pub(crate) struct Parker {
    token: Token,
    plain: Plain,
    // Completed looks at the queue. An awake owner whose count stands still
    // is stuck in one poll.
    looks: AtomicUsize,
    attended: AtomicBool,
    queue: Weak<Reactor>,
}

impl Parker {
    pub(crate) fn unpark(&self) {
        if self.token.notify() && !self.plain.wake() {
            // A parked owner holds its queue.
            if let Some(queue) = self.queue.upgrade() {
                queue.interrupt();
            }
        }
    }

    fn quiet(&self) -> bool {
        self.token.parked() || !self.attended.load(Ordering::SeqCst)
    }
}

/// The owners that a reactor thread watches.
pub(super) struct Watch {
    rest: Rest,
    owners: Mutex<Vec<(Arc<Parker>, usize)>>,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            rest: Rest::new(),
            owners: Mutex::default(),
        }
    }
}

impl Watch {
    fn begin_rest(&self) -> bool {
        self.rest
            .begin(|| self.owners.lock().unwrap().iter().all(|(o, _)| o.quiet()))
    }

    /// Collect the queues of stuck owners. Also tells whether any owner was
    /// active since the last check.
    fn check(&self) -> (Vec<Arc<Reactor>>, bool) {
        let mut stuck = Vec::new();
        let mut active = false;
        for (owner, seen) in self.owners.lock().unwrap().iter_mut() {
            let looks = owner.looks.load(Ordering::Acquire);
            let moved = std::mem::replace(seen, looks) != looks;
            let quiet = owner.quiet();
            active |= moved || !quiet;
            // An owner without sockets and timers does not look. Nothing
            // waits for it.
            if !moved && !quiet {
                stuck.extend(owner.queue.upgrade().filter(|queue| !queue.idle()));
            }
        }
        (stuck, active)
    }
}

impl Reactor {
    /// Body of the reactor thread. Serves its own queue and watches owners.
    pub(super) fn run(&self) {
        let mut events = Events::with_capacity(256);
        let mut next: Option<Instant> = None;
        loop {
            if next.is_none() && !self.watch.begin_rest() {
                next = Some(Instant::now() + CHECK);
            }
            let limit = next.map(|t| t.saturating_duration_since(Instant::now()));
            if let Err(error) = self.wait(&mut events, limit) {
                return self.fail(error);
            }
            // Keep checking for a while after an owner woke up. A busy owner
            // would otherwise interrupt this thread for every event.
            if next.is_none() && self.watch.rest.end() {
                next = Some(Instant::now() + CHECK);
            }
            if self.dispatch(&mut events) && self.stopping() {
                return;
            }
            if next.is_some_and(|t| t <= Instant::now()) {
                let (stuck, active) = self.watch.check();
                for queue in stuck {
                    queue.relieve(&mut events);
                    queue.deadlines.expire(Instant::now());
                }
                next = active.then(|| Instant::now() + CHECK);
            }
        }
    }

    /// Whether a look can find neither events nor timers.
    fn idle(&self) -> bool {
        self.vacant() && self.deadlines.vacant()
    }

    /// Deliver events for an owner that cannot. It may wake up and wait on
    /// the queue at the same time. Each event goes to one of the two.
    fn relieve(&self, events: &mut Events) {
        for _ in 0..RELIEF {
            // The owner meets the same error and reports it.
            if self.wait(events, Some(Duration::ZERO)).is_err() {
                return;
            }
            let full = events.len() == events.capacity();
            if self.dispatch(events) {
                // This interrupt was meant for the owner.
                self.interrupt();
            }
            if !full {
                return;
            }
        }
    }

    /// Make every wait on this queue try again and check its home. Timers
    /// register elsewhere.
    fn evict(&self) {
        for interest in self.interests() {
            interest.readers.notify_guarded();
            interest.writers.notify_guarded();
        }
        self.deadlines.evict();
    }
}

/// A private queue. Create it anywhere and move it to the owner.
pub(crate) struct Driver {
    queue: Arc<Reactor>,
    alarm: Alarm,
    // Keeps the watchdog running.
    shared: Arc<Reactor>,
    parker: Arc<Parker>,
}

impl Driver {
    pub(crate) fn new() -> io::Result<Self> {
        let queue = Reactor::create()?;
        queue.enable_interrupt()?;
        let alarm = Alarm::new(&queue)?;
        let shared = Reactor::get()?;
        shared.enable_interrupt()?;
        let parker = Arc::new(Parker {
            token: Token::new(),
            plain: Plain::new(),
            looks: AtomicUsize::new(0),
            attended: AtomicBool::new(false),
            queue: Arc::downgrade(&queue),
        });
        let mut owners = shared.watch.owners.lock().unwrap();
        owners.push((parker.clone(), 0));
        drop(owners);
        Ok(Self {
            queue,
            alarm,
            shared,
            parker,
        })
    }

    fn look(&self) {
        self.parker.looks.fetch_add(1, Ordering::AcqRel);
    }

    /// Owner only, on every change from quiet to awake.
    fn awake(&self) {
        self.look();
        if self.shared.watch.rest.disturb() {
            self.shared.interrupt();
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let mut owners = self.shared.watch.owners.lock().unwrap();
        owners.retain(|(owner, _)| !Arc::ptr_eq(owner, &self.parker));
    }
}

/// The owner's side of a driver.
pub(crate) struct Poller {
    driver: Driver,
    events: Events,
    left: u8,
    // End of the last wait on the queue.
    seen: Instant,
}

impl Poller {
    pub(crate) fn new(driver: Driver) -> Self {
        Self {
            driver,
            events: Events::with_capacity(256),
            left: TURNS,
            seen: Instant::now(),
        }
    }

    pub(crate) fn parker(&self) -> &Arc<Parker> {
        &self.driver.parker
    }

    /// Sleep until an event, a notification or the next deadline. Can return
    /// early, so check the run queue before every call and after it.
    pub(crate) fn park(&mut self) {
        let parker = &self.driver.parker;
        let token = &parker.token;
        // Only this thread registers sockets and timers. Without any, only a
        // notification can end the sleep.
        let plain = self.driver.queue.idle();
        parker.plain.choose(plain);
        if !token.prepare() {
            // Endless notifications must not hide the events either.
            self.turn();
            return;
        }
        if plain {
            parker.plain.sleep(token);
            token.resume();
            self.driver.awake();
            return;
        }
        if self.driver.queue.failed() {
            // Interrupts may be lost too. Look at the token and the timers
            // instead. Late ends of these sleeps do not matter beside that.
            let timers = &self.driver.queue.deadlines;
            while token.parked() && timers.next().is_none_or(|due| due > Instant::now()) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        self.serve(true);
    }

    /// Call at the end of every turn. Looks at the queue and the timers once in
    /// a while, by count and by time, so that long turns delay an event by at
    /// most the one that is running. Returns true if this turn looked and could
    /// run wakers.
    pub(crate) fn turn(&mut self) -> bool {
        // Only this thread registers here, so nothing can appear unnoticed.
        // The clock runs on, which makes the turn of the first registration
        // end with a look. An interrupt left in the queue is for a park that
        // has already ended.
        if self.driver.queue.idle() {
            return false;
        }
        self.left -= 1;
        if self.left == 0 || self.due() {
            self.serve(false);
            return true;
        }
        false
    }

    fn due(&self) -> bool {
        self.seen.elapsed() >= PATIENCE
    }

    fn serve(&mut self, sleep: bool) {
        self.left = TURNS;
        let queue = &self.driver.queue;
        let result = if queue.failed() {
            Ok(())
        } else if sleep {
            // Only this thread adds timers, so no earlier one can appear.
            let due = queue.deadlines.next();
            queue.sleep(&mut self.events, due, &mut self.driver.alarm)
        } else if queue.vacant() {
            Ok(()) // Only timers, which need no system call.
        } else {
            queue.wait(&mut self.events, Some(Duration::ZERO))
        };
        self.seen = Instant::now();
        if sleep {
            self.driver.parker.token.resume();
            self.driver.awake();
        } else {
            self.driver.look();
        }
        match result {
            Ok(()) => {
                queue.dispatch(&mut self.events);
            }
            Err(error) => queue.fail(error),
        }
        queue.deadlines.expire(self.seen);
    }
}

/// Restores the previous driver of this thread on drop.
pub(crate) struct Attending {
    outer: Option<Arc<Reactor>>,
    owner: Option<(Arc<Reactor>, Arc<Parker>)>,
}

/// Make this the driver of the current thread. None hides an outer one, whose
/// owner cannot poll it until the guard is dropped.
pub(crate) fn attend(poller: Option<&Poller>) -> Attending {
    let owner = poller.map(|p| (p.driver.queue.clone(), p.driver.parker.clone()));
    let outer = CURRENT.replace(owner.as_ref().map(|(queue, _)| queue.clone()));
    if let Some(poller) = poller {
        poller.driver.parker.attended.store(true, Ordering::SeqCst);
        poller.driver.awake();
    }
    Attending { outer, owner }
}

impl Drop for Attending {
    fn drop(&mut self) {
        // From here on no wait can choose this queue. Then release the ones
        // that did.
        let _ = CURRENT.try_with(|slot| slot.replace(self.outer.take()));
        if let Some((queue, parker)) = self.owner.take() {
            parker.attended.store(false, Ordering::SeqCst);
            queue.evict();
        }
    }
}

// Values of Home::place besides the address of a private queue.
const SHARED: usize = 0;
const SETTLED: usize = 1;

struct Registration {
    queue: Arc<Reactor>,
    key: Key,
    moved: bool,
}

/// Where a descriptor is registered. It follows its task to another driver
/// once. After that it stays with the reactor thread.
pub(super) struct Home {
    place: AtomicUsize,
    at: Mutex<Registration>,
}

impl Home {
    /// Register with the current driver or the reactor thread.
    pub(super) fn nearest(fd: BorrowedFd<'_>, interest: &Arc<Interest>) -> io::Result<Self> {
        let (queue, place) = match current() {
            Some(queue) => {
                let place = address(&queue);
                (queue, place)
            }
            None => (Reactor::get()?, SHARED),
        };
        let key = queue.insert(fd, interest)?;
        Ok(Self::new(queue, key, place))
    }

    /// A registration that never moves.
    #[cfg(test)]
    pub(super) fn fixed(queue: Arc<Reactor>, key: Key) -> Self {
        Self::new(queue, key, SETTLED)
    }

    fn new(queue: Arc<Reactor>, key: Key, place: usize) -> Self {
        Self {
            place: AtomicUsize::new(place),
            at: Mutex::new(Registration {
                queue,
                key,
                moved: false,
            }),
        }
    }

    /// Call between subscribing and retrying. Afterwards some thread serves
    /// the registration, or will notify the subscription when it stops.
    #[inline]
    pub(super) fn settle(&self, fd: BorrowedFd<'_>, interest: &Arc<Interest>) -> io::Result<()> {
        let place = self.place.load(Ordering::SeqCst);
        if place == SETTLED {
            return Ok(());
        }
        let here = CURRENT
            .try_with(|slot| {
                let slot = slot.borrow();
                let queue = slot.as_ref().filter(|queue| !queue.failed());
                queue.map_or(SHARED, address)
            })
            .unwrap_or(SHARED);
        if place == here {
            return Ok(());
        }
        self.relocate(fd, interest)
    }

    #[cold]
    fn relocate(&self, fd: BorrowedFd<'_>, interest: &Arc<Interest>) -> io::Result<()> {
        let mut at = self.at.lock().unwrap();
        let place = self.place.load(Ordering::SeqCst);
        let here = current();
        // Another waiter can have moved it meanwhile.
        if place == SETTLED || place == here.as_ref().map_or(SHARED, address) {
            return Ok(());
        }
        let (queue, place) = match here {
            Some(queue) if !at.moved => {
                let place = address(&queue);
                (queue, place)
            }
            _ => (Reactor::get()?, SETTLED),
        };
        // Add first. The new queue reports readiness that already exists, so
        // nothing depends on events still in the old one.
        let key = queue.insert(fd, interest)?;
        let old = std::mem::replace(
            &mut *at,
            Registration {
                queue,
                key,
                moved: true,
            },
        );
        self.place.store(place, Ordering::SeqCst);
        old.queue.remove(fd, old.key);
        Ok(())
    }

    pub(super) fn remove(&mut self, fd: BorrowedFd<'_>, interest: &Arc<Interest>) {
        let at = self.at.get_mut().unwrap_or_else(|e| e.into_inner());
        at.queue.remove(fd, at.key);
        // Dispatch upgrades under the table lock. If it still holds a reference,
        // don't leave it the last drop of a forgotten wait on the opposite side.
        if Arc::strong_count(interest) > 1 {
            interest.retire_abandoned();
        }
        // Unlike a move, final removal ends polls kept separately from the fd.
        interest.end_polls();
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn key(&self) -> Key {
        self.at.lock().unwrap().key
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
