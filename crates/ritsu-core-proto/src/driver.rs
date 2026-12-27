//! Turns events and deadlines into wakes, and lets workers sleep.
//!
//! A [`Hub`] is an event queue of the kernel with the sources and timers that belong to
//! it. There are two arrangements, chosen when the crate is built:
//!
//! | | A, the default | B, `shared-driver` |
//! | --- | --- | --- |
//! | Hubs | One for each worker. A source stays where it was added | One for the runtime |
//! | Who waits in it | Its worker | The sleeper that got the role. Others wait for their bell |
//! | A worker returns with events | | It gives the role to another sleeper, then runs tasks |
//! | A worker is stuck | A sleeper or a busy worker looks into its hub | Nothing to do, the role is taken by others |
//!
//! **No wake is lost.** Each worker has a token. A waker sets it, and only the one that
//! replaces PARKED ends the sleep. The sleeper decides where it sleeps before it sets
//! PARKED. The notification of a hub ends one wait only, so whoever looks into the hub of
//! another worker repeats it if that worker has a token.
use crate::{
    slab::Slab,
    sys::{
        self,
        events::{Buffer, Queue},
        sync::{
            atomic::{
                AtomicBool, AtomicU8, AtomicUsize,
                Ordering::{Relaxed, SeqCst},
            },
            Mutex,
        },
        Event,
    },
};
use std::{collections::BTreeMap, io, sync::Arc, task::Waker, time::Instant};

use crate::source::Readiness;

const EMPTY: u8 = 0;
const PARKED: u8 = 1;
const NOTIFIED: u8 = 2;

pub(crate) const SHARED: bool = cfg!(feature = "shared-driver");
const NOBODY: usize = usize::MAX;

/// Where one worker sleeps.
#[repr(align(128))]
struct Seat {
    token: AtomicU8,
    /// Whether it sleeps in its hub. Written before PARKED.
    in_hub: AtomicBool,
    bell: Bell,
}

/// The sleep of a worker that does not wait in a hub.
#[cfg(not(ritsu_model = "shuttle"))]
#[derive(Default)]
struct Bell {
    lock: Mutex<()>,
    rung: sys::sync::Condvar,
}
#[cfg(not(ritsu_model = "shuttle"))]
impl Bell {
    fn new() -> io::Result<Self> {
        Ok(Self::default())
    }

    fn wait(&self, token: &AtomicU8, deadline: Option<Instant>) {
        let limit = deadline.map(|due| due.saturating_duration_since(sys::time::now()));
        let mut guard = self.lock.lock().unwrap();
        while token.load(SeqCst) == PARKED {
            match limit {
                None => guard = self.rung.wait(guard).unwrap(),
                Some(limit) => {
                    drop(self.rung.wait_timeout(guard, limit).unwrap());
                    break;
                }
            }
        }
    }

    fn ring(&self) {
        // The lock is held from the look at the token to the sleep.
        drop(self.lock.lock().unwrap());
        self.rung.notify_one();
    }
}

/// The condition variable of Shuttle never times out, and then a watcher never looks. A
/// queue without sources sleeps by the clock of the simulated world.
#[cfg(ritsu_model = "shuttle")]
struct Bell(Queue);
#[cfg(ritsu_model = "shuttle")]
impl Bell {
    fn new() -> io::Result<Self> {
        Queue::new().map(Self)
    }

    fn wait(&self, _: &AtomicU8, deadline: Option<Instant>) {
        self.0
            .wait(&mut Queue::buffer(), &mut Vec::new(), false, deadline);
    }

    fn ring(&self) {
        self.0.notify();
    }
}

struct Sources {
    live: Slab<(u64, Arc<Readiness>)>,
    /// Numbers are never repeated, so a stale key cannot reach a new source.
    next: u64,
}

const SLOT_BITS: u32 = 24;

#[derive(Default)]
struct Timers {
    waiting: BTreeMap<(Instant, u64), Waker>,
    next: u64,
}

#[repr(align(128))]
pub(crate) struct Hub {
    queue: Queue,
    sources: Mutex<Sources>,
    timers: Mutex<Timers>,
    /// Sources and timers. Without any, nothing but a waker ends a sleep.
    used: AtomicUsize,
    /// Only a hint whether the clock has to be read.
    timed: AtomicUsize,
    /// Who waits in the queue or looks into it. B only.
    role: AtomicUsize,
}

pub(crate) struct Driver {
    hubs: Box<[Hub]>,
    seats: Box<[Seat]>,
    closed: AtomicBool,
}

/// Memory that one worker uses again and again.
pub(crate) struct Scratch {
    raw: Buffer,
    events: Vec<Event>,
    ready: Vec<(Event, Arc<Readiness>)>,
    wakers: Vec<Waker>,
}
impl Scratch {
    pub(crate) fn new() -> Self {
        Self {
            raw: Queue::buffer(),
            events: Vec::new(),
            ready: Vec::new(),
            wakers: Vec::new(),
        }
    }
}

/// The name of a timer.
#[derive(Clone, Copy)]
pub(crate) struct Alarm {
    pub(crate) hub: usize,
    key: (Instant, u64),
}

impl Hub {
    fn new() -> io::Result<Self> {
        Ok(Self {
            queue: Queue::new()?,
            sources: Mutex::new(Sources {
                live: Slab::default(),
                next: 0,
            }),
            timers: Mutex::default(),
            used: AtomicUsize::new(0),
            timed: AtomicUsize::new(0),
            role: AtomicUsize::new(NOBODY),
        })
    }

    fn next_deadline(&self) -> Option<Instant> {
        if self.timed.load(SeqCst) == 0 {
            return None;
        }
        let timers = self.timers.lock().unwrap();
        timers.waiting.first_key_value().map(|(key, _)| key.0)
    }

    /// Deliver what `wait` returned, then the timers that are due. Wakers run without
    /// a lock.
    fn deliver(&self, scratch: &mut Scratch) {
        if !scratch.events.is_empty() {
            let sources = self.sources.lock().unwrap();
            for event in scratch.events.drain(..) {
                let slot = (event.key & ((1 << SLOT_BITS) - 1)) as u32;
                match sources.live.get(slot) {
                    Some((number, source)) if *number == event.key >> SLOT_BITS => {
                        scratch.ready.push((event, source.clone()));
                    }
                    // The source was removed after the kernel reported it.
                    _ => {}
                }
            }
            drop(sources);
            for (event, source) in scratch.ready.drain(..) {
                source.set(&event, |waker| scratch.wakers.push(waker));
            }
        }
        if self.timed.load(SeqCst) != 0 {
            let now = sys::time::now();
            let mut timers = self.timers.lock().unwrap();
            while let Some(first) = timers.waiting.first_entry() {
                if first.key().0 > now {
                    break;
                }
                scratch.wakers.push(first.remove());
                self.timed.fetch_sub(1, SeqCst);
                self.used.fetch_sub(1, SeqCst);
            }
        }
        for waker in scratch.wakers.drain(..) {
            crate::task::call(waker);
        }
    }
}

impl Driver {
    pub(crate) fn new(workers: usize) -> io::Result<Self> {
        let hubs = if SHARED { 1 } else { workers };
        Ok(Self {
            hubs: (0..hubs).map(|_| Hub::new()).collect::<io::Result<_>>()?,
            seats: (0..workers)
                .map(|_| {
                    Ok(Seat {
                        token: AtomicU8::new(EMPTY),
                        in_hub: AtomicBool::new(false),
                        bell: Bell::new()?,
                    })
                })
                .collect::<io::Result<_>>()?,
            closed: AtomicBool::new(false),
        })
    }

    pub(crate) fn hub_of(worker: usize) -> usize {
        if SHARED {
            0
        } else {
            worker
        }
    }

    fn take_role(&self, hub: &Hub, worker: usize) -> bool {
        !SHARED
            || hub.role.load(Relaxed) == NOBODY
                && hub
                    .role
                    .compare_exchange(NOBODY, worker, SeqCst, SeqCst)
                    .is_ok()
    }

    fn leave_role(&self, hub: &Hub) {
        if SHARED {
            hub.role.store(NOBODY, SeqCst);
        }
    }

    /// Whether a hub in use has nobody waiting in it, although that can be anyone.
    pub(crate) fn needs_waiter(&self) -> bool {
        SHARED && self.hubs[0].used.load(SeqCst) != 0 && self.hubs[0].role.load(SeqCst) == NOBODY
    }

    /// Sleep until `unpark`, an event, a deadline or the limit. Returns whether it was
    /// `unpark`. `left` runs after the role was given up and before any waker, unless only
    /// the limit has passed.
    pub(crate) fn park(
        &self,
        worker: usize,
        limit: Option<Instant>,
        scratch: &mut Scratch,
        left: impl FnOnce(),
    ) -> bool {
        let seat = &self.seats[worker];
        let hub = &self.hubs[Self::hub_of(worker)];
        let in_hub = hub.used.load(SeqCst) != 0 && self.take_role(hub, worker);
        seat.in_hub.store(in_hub, SeqCst);
        if seat
            .token
            .compare_exchange(EMPTY, PARKED, SeqCst, SeqCst)
            .is_err()
        {
            seat.token.swap(EMPTY, SeqCst);
            if in_hub {
                self.leave_role(hub);
                left();
            }
            return true;
        }
        if in_hub {
            // A timer that is added later and is due earlier sets the token.
            let deadline = [hub.next_deadline(), limit].into_iter().flatten().min();
            hub.queue
                .wait(&mut scratch.raw, &mut scratch.events, false, deadline);
        } else {
            seat.bell.wait(&seat.token, limit);
        }
        let woken = seat.token.swap(EMPTY, SeqCst) == NOTIFIED;
        if in_hub {
            self.leave_role(hub);
            // After the limit alone the worker still counts as asleep.
            let due = || {
                hub.next_deadline()
                    .is_some_and(|due| due <= sys::time::now())
            };
            if woken || !scratch.events.is_empty() || due() {
                left();
                hub.deliver(scratch);
            }
        }
        woken
    }

    pub(crate) fn unpark(&self, worker: usize) {
        let seat = &self.seats[worker];
        if seat.token.swap(NOTIFIED, SeqCst) != PARKED {
            return;
        }
        if seat.in_hub.load(SeqCst) {
            self.hubs[Self::hub_of(worker)].queue.notify();
        } else {
            seat.bell.ring();
        }
    }

    /// Whether a look can find anything.
    pub(crate) fn is_used(&self, hub: usize) -> bool {
        self.hubs[hub].used.load(SeqCst) != 0
    }

    /// Deliver what is there without waiting. `worker` is the current one and `hub` can
    /// belong to another.
    pub(crate) fn look(&self, worker: usize, hub: usize, scratch: &mut Scratch) {
        let place = &self.hubs[hub];
        if place.used.load(SeqCst) == 0 || !self.take_role(place, worker) {
            return;
        }
        place
            .queue
            .wait(&mut scratch.raw, &mut scratch.events, true, None);
        self.leave_role(place);
        if !SHARED && hub != worker && self.seats[hub].token.load(SeqCst) == NOTIFIED {
            // This look may have taken the notification that ends its sleep.
            place.queue.notify();
        }
        place.deliver(scratch);
    }

    /// Someone has to notice a change in a hub: its worker, or whoever has the role.
    fn disturb(&self, hub: usize, current: Option<usize>) -> bool {
        let waiter = if SHARED {
            self.hubs[0].role.load(SeqCst)
        } else {
            hub
        };
        if waiter == NOBODY {
            return false;
        }
        if current != Some(waiter) {
            self.unpark(waiter);
        }
        true
    }

    /// Returns the key of the source. `current` is the worker that calls this.
    pub(crate) fn add<S>(
        &self,
        hub: usize,
        current: Option<usize>,
        readiness: Arc<Readiness>,
        register: impl FnOnce(&Queue, u64) -> io::Result<S>,
    ) -> io::Result<u64> {
        let place = &self.hubs[hub];
        let mut sources = place.sources.lock().unwrap();
        if self.closed.load(SeqCst) {
            return Err(io::Error::other("the runtime has ended"));
        }
        sources.next += 1;
        let number = sources.next;
        assert!(number < 1 << (64 - SLOT_BITS), "source numbers are used up");
        let slot = sources.live.insert((number, readiness));
        drop(sources);
        let key = number << SLOT_BITS | u64::from(slot);
        assert!(slot < 1 << SLOT_BITS, "too many sources");
        place.used.fetch_add(1, SeqCst);
        if let Err(error) = register(&place.queue, key) {
            self.remove(hub, key);
            return Err(error);
        }
        if current != Some(hub) || SHARED {
            self.disturb(hub, current);
        }
        Ok(key)
    }

    pub(crate) fn remove(&self, hub: usize, key: u64) {
        let place = &self.hubs[hub];
        let slot = (key & ((1 << SLOT_BITS) - 1)) as u32;
        let removed = place.sources.lock().unwrap().live.remove(slot);
        if removed.is_some() {
            place.used.fetch_sub(1, SeqCst);
        }
    }

    /// Wake at `due`. The sleeper of the hub is told if this is earlier than all others.
    pub(crate) fn alarm(
        &self,
        hub: usize,
        current: Option<usize>,
        due: Instant,
        waker: Waker,
    ) -> Alarm {
        let place = &self.hubs[hub];
        let mut timers = place.timers.lock().unwrap();
        timers.next += 1;
        let key = (due, timers.next);
        let first = timers
            .waiting
            .first_key_value()
            .is_none_or(|(first, _)| *first > key);
        timers.waiting.insert(key, waker);
        place.timed.fetch_add(1, SeqCst);
        place.used.fetch_add(1, SeqCst);
        drop(timers);
        if first && (SHARED || current != Some(hub)) {
            self.disturb(hub, current);
        }
        Alarm { hub, key }
    }

    /// Replace the waker. Returns false if the timer has fired.
    pub(crate) fn renew(&self, alarm: Alarm, waker: &Waker) -> bool {
        let mut old = None;
        let mut timers = self.hubs[alarm.hub].timers.lock().unwrap();
        let Some(slot) = timers.waiting.get_mut(&alarm.key) else {
            return false;
        };
        if !slot.will_wake(waker) {
            old = Some(std::mem::replace(slot, waker.clone()));
        }
        drop(timers);
        drop(old);
        true
    }

    pub(crate) fn cancel(&self, alarm: Alarm) {
        let place = &self.hubs[alarm.hub];
        let removed = place.timers.lock().unwrap().waiting.remove(&alarm.key);
        if removed.is_some() {
            place.timed.fetch_sub(1, SeqCst);
            place.used.fetch_sub(1, SeqCst);
        }
    }

    #[cfg(ritsu_model)]
    pub(crate) fn describe(&self, worker: usize) -> String {
        let seat = &self.seats[worker];
        format!("{:?} in hub {:?}", seat.token, seat.in_hub)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(SeqCst)
    }

    /// Nobody waits in the hubs any more. Wake everything, so that it can see that.
    pub(crate) fn close(&self) {
        self.closed.store(true, SeqCst);
        for hub in &self.hubs {
            let sources: Vec<_> = {
                let sources = hub.sources.lock().unwrap();
                sources
                    .live
                    .iter()
                    .map(|(_, source)| source.clone())
                    .collect()
            };
            let mut wakers: Vec<_> = {
                let mut timers = hub.timers.lock().unwrap();
                std::mem::take(&mut timers.waiting).into_values().collect()
            };
            for source in sources {
                let event = Event {
                    key: 0,
                    readable: true,
                    writable: true,
                    closed: true,
                    urgent: false,
                };
                source.set(&event, |waker| wakers.push(waker));
            }
            wakers.into_iter().for_each(crate::task::call);
        }
    }
}
