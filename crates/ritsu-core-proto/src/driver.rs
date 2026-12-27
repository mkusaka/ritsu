//! Turns events and deadlines into wakes, and lets workers sleep.
//!
//! The runtime has one event queue of the kernel, with all sources and timers. One worker
//! at a time has the role to wait in it. The others wait for their own bell.
//!
//! - Every worker that goes to sleep takes the role if it is free and there are sources or
//!   timers. Whoever adds one looks whether somebody has the role, and calls a sleeper if not.
//! - A worker leaves the role before it runs a task. If that takes long, a sleeper whose
//!   limit ends takes the role. See `duty`, which `proofs/watch.rs` covers.
//!
//! **No wake is lost.** Each worker has a token. A waker sets it, and only the one that
//! replaces PARKED ends the sleep. The sleeper decides where it sleeps before it sets
//! PARKED.
use crate::{
    duty::Duty,
    marks::{Attend, Me, Use},
    runtime::{count, lock_counted, Count},
    slab::Slab,
    sys::{
        self,
        events::{Buffer, Queue},
        sync::{
            atomic::{AtomicBool, AtomicU8, Ordering::SeqCst},
            Mutex, MutexGuard,
        },
        Event,
    },
};
use std::{io, sync::Arc, task::Waker, time::Instant};

pub(crate) use crate::timers::Alarm;
use crate::{source::Readiness, timers::Timers};

const EMPTY: u8 = 0;
const PARKED: u8 = 1;
const NOTIFIED: u8 = 2;

/// Where one worker sleeps.
#[repr(align(128))]
struct Seat {
    token: AtomicU8,
    /// Whether it sleeps in the event queue. Written before PARKED.
    in_queue: AtomicBool,
    bell: Bell,
}

/// The sleep of a worker that does not wait in the event queue.
#[cfg(not(any(ritsu_model = "shuttle", all(not(ritsu_model), target_os = "macos"))))]
#[derive(Default)]
struct Bell {
    lock: Mutex<()>,
    rung: sys::sync::Condvar,
}
#[cfg(not(any(ritsu_model = "shuttle", all(not(ritsu_model), target_os = "macos"))))]
impl Bell {
    fn new() -> io::Result<Self> {
        Ok(Self::default())
    }

    fn wait(&self, token: &AtomicU8, deadline: Option<Instant>, _: &mut Scratch) {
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

/// An event queue without sources, one descriptor for each worker.
///
/// On macOS a condition variable with a limit ended up to 160 ms late, and the watcher has a
/// limit of a millisecond. In Shuttle it never times out, while a queue sleeps by the clock of
/// the simulated world.
#[cfg(any(ritsu_model = "shuttle", all(not(ritsu_model), target_os = "macos")))]
struct Bell(Queue);
#[cfg(any(ritsu_model = "shuttle", all(not(ritsu_model), target_os = "macos")))]
impl Bell {
    fn new() -> io::Result<Self> {
        Queue::new().map(Self)
    }

    /// A ring stays in the queue until a wait takes it. One that comes after the limit ends
    /// a later wait early, so this looks at the token again.
    fn wait(&self, token: &AtomicU8, deadline: Option<Instant>, scratch: &mut Scratch) {
        while token.load(SeqCst) == PARKED {
            let (raw, events) = (&mut scratch.raw, &mut scratch.events);
            self.0.wait(raw, events, false, || None, deadline);
            if deadline.is_some_and(|due| due <= sys::time::now()) {
                break;
            }
        }
    }

    fn ring(&self) {
        self.0.notify();
    }
}

struct Sources {
    live: Slab<(u64, Arc<Readiness>, Use)>,
    /// Numbers are never repeated, so a stale key cannot reach a new source.
    next: u64,
}

const SLOT_BITS: u32 = 24;

pub(crate) struct Driver {
    /// Who sleeps, and who waits in the queue.
    pub(crate) duty: Duty,
    queue: Queue,
    sources: Mutex<Sources>,
    timers: Timers<Use>,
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
    pub(crate) fn new(events: usize) -> Self {
        Self {
            raw: Queue::buffer(events),
            events: Vec::new(),
            ready: Vec::new(),
            wakers: Vec::new(),
        }
    }
}

impl Driver {
    pub(crate) fn new(workers: usize, duty: Duty) -> io::Result<Self> {
        let seat = || {
            Ok(Seat {
                token: AtomicU8::new(EMPTY),
                in_queue: AtomicBool::new(false),
                bell: Bell::new()?,
            })
        };
        Ok(Self {
            duty,
            queue: Queue::new()?,
            sources: Mutex::new(Sources {
                live: Slab::default(),
                next: 0,
            }),
            timers: Timers::new(workers),
            seats: (0..workers).map(|_| seat()).collect::<io::Result<_>>()?,
            closed: AtomicBool::new(false),
        })
    }

    fn sources(&self) -> MutexGuard<'_, Sources> {
        lock_counted(&self.sources, Count::SourceLocks, Count::SourcesContended)
    }

    /// Deliver what `wait` returned, then the timers that are due. Wakers run without
    /// a lock.
    fn deliver(&self, scratch: &mut Scratch) {
        if !scratch.events.is_empty() {
            let sources = self.sources();
            for event in scratch.events.drain(..) {
                let slot = (event.key & ((1 << SLOT_BITS) - 1)) as u32;
                match sources.live.get(slot) {
                    Some((number, source, _)) if *number == event.key >> SLOT_BITS => {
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
        let end = |one| self.duty.remove(one);
        self.timers.take_due(&mut scratch.wakers, end);
        for waker in scratch.wakers.drain(..) {
            crate::task::call(waker);
        }
    }

    /// Call a sleeper if there can be events and nobody waits for them. `by` comes from the one
    /// who added a source or a timer.
    pub(crate) fn attend(&self, mut by: Option<Attend>) {
        if self.duty.needs_waiter(&mut by) {
            count(Count::Handovers, 1);
            if let Some(call) = self.duty.call(&mut by) {
                count(Count::Calls, 1);
                self.unpark(call.worker());
            }
        }
    }

    /// Sleep until `unpark`, an event, a deadline or the limit. Returns whether it was
    /// `unpark`. `left` runs after the role was given up and before any waker, unless only
    /// the limit has passed.
    pub(crate) fn park(
        &self,
        me: &mut Me,
        limit: Option<Instant>,
        scratch: &mut Scratch,
        left: impl FnOnce(&mut Me),
    ) -> bool {
        let seat = &self.seats[me.worker()];
        let in_queue = self.duty.take_role(me);
        seat.in_queue.store(in_queue, SeqCst);
        if seat
            .token
            .compare_exchange(EMPTY, PARKED, SeqCst, SeqCst)
            .is_err()
        {
            seat.token.swap(EMPTY, SeqCst);
            if in_queue {
                self.duty.end_role(me);
                left(me);
            }
            return true;
        }
        if in_queue {
            // A timer that is added later and is due earlier moves the alarm or sets the token.
            let (raw, events) = (&mut scratch.raw, &mut scratch.events);
            self.queue
                .wait(raw, events, false, || self.timers.first(), limit);
        } else {
            seat.bell.wait(&seat.token, limit, scratch);
        }
        let woken = seat.token.swap(EMPTY, SeqCst) == NOTIFIED;
        if in_queue {
            self.duty.end_role(me);
            // After the limit alone the worker still counts as asleep.
            let due = || {
                self.timers
                    .first()
                    .is_some_and(|due| due <= sys::time::now())
            };
            if woken || !scratch.events.is_empty() || due() {
                left(me);
                self.deliver(scratch);
            }
        }
        woken
    }

    pub(crate) fn unpark(&self, worker: usize) {
        let seat = &self.seats[worker];
        if seat.token.swap(NOTIFIED, SeqCst) != PARKED {
            return;
        }
        if seat.in_queue.load(SeqCst) {
            self.queue.notify();
        } else {
            seat.bell.ring();
        }
    }

    /// Deliver what is there without waiting, unless somebody waits for it already.
    pub(crate) fn look(&self, me: &mut Me, scratch: &mut Scratch) {
        if !self.duty.take_role(me) {
            return;
        }
        self.queue
            .wait(&mut scratch.raw, &mut scratch.events, true, || None, None);
        self.duty.end_role(me);
        self.deliver(scratch);
    }

    /// Whoever waits in the queue has to notice a new first timer. `current` is the worker
    /// that calls this.
    fn hasten(&self, current: Option<usize>) {
        // Whoever takes the role later sees the timer.
        let Some(waiter) = self.duty.waiter() else {
            return;
        };
        if current == Some(waiter) {
            return;
        }
        if !self.queue.set_alarm(|| self.timers.first()) {
            self.unpark(waiter);
        }
    }

    /// Returns the key of the source.
    pub(crate) fn add(
        &self,
        readiness: Arc<Readiness>,
        register: impl FnOnce(&Queue, u64) -> io::Result<()>,
    ) -> io::Result<u64> {
        let mut sources = self.sources();
        if self.closed.load(SeqCst) {
            return Err(io::Error::other("the runtime has ended"));
        }
        sources.next += 1;
        let number = sources.next;
        assert!(number < 1 << (64 - SLOT_BITS), "source numbers are used up");
        let (one, by) = self.duty.add();
        let slot = sources.live.insert((number, readiness, one));
        drop(sources);
        assert!(slot < 1 << SLOT_BITS, "too many sources");
        let key = number << SLOT_BITS | u64::from(slot);
        let registered = register(&self.queue, key);
        if registered.is_err() {
            self.remove(key);
        }
        self.attend(Some(by));
        registered.map(|()| key)
    }

    pub(crate) fn remove(&self, key: u64) {
        let slot = (key & ((1 << SLOT_BITS) - 1)) as u32;
        let removed = self.sources().live.remove(slot);
        if let Some((_, _, one)) = removed {
            self.duty.remove(one);
        }
    }

    /// Wake at `due`. Whoever waits in the queue is told if this is earlier than all
    /// others.
    pub(crate) fn alarm(&self, current: Option<usize>, due: Instant, waker: Waker) -> Alarm {
        let mut by = None;
        let (alarm, first) = self.timers.add(current, due, waker, || {
            let (one, attend) = self.duty.add();
            by = Some(attend);
            one
        });
        // Another store can have an earlier one.
        if first && self.timers.first().is_none_or(|first| first >= due) {
            self.hasten(current);
        }
        // Only the first timer of a store can be the first thing that needs a waiter.
        if by.is_some() {
            self.attend(by);
        }
        alarm
    }

    /// Replace the waker. Returns false if the timer has fired.
    pub(crate) fn renew(&self, alarm: Alarm, waker: &Waker) -> bool {
        self.timers.renew(alarm, waker)
    }

    pub(crate) fn cancel(&self, alarm: Alarm) {
        if let Some(one) = self.timers.cancel(alarm) {
            self.duty.remove(one);
        }
    }

    #[cfg(ritsu_model)]
    pub(crate) fn describe(&self, worker: usize) -> String {
        let seat = &self.seats[worker];
        format!("{:?} in queue {:?}", seat.token, seat.in_queue)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(SeqCst)
    }

    /// Nobody waits in the queue any more. Wake everything, so that it can see that.
    pub(crate) fn close(&self) {
        self.closed.store(true, SeqCst);
        let sources: Vec<_> = {
            let sources = self.sources();
            sources
                .live
                .iter()
                .map(|(_, source, _)| source.clone())
                .collect()
        };
        let mut wakers = Vec::new();
        self.timers.take_all(&mut wakers);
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
