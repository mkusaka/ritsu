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
//! The steps of a sleep are in `duty`. Here is what each of them does with the kernel.
use crate::{
    duty::Duty,
    marks::{Attend, Me, RingAt, Use, Wake},
    runtime::{count, lock_counted, Count},
    slab::Slab,
    sys::{
        self,
        events::{Buffer, Queue},
        sync::{
            atomic::{AtomicBool, Ordering::SeqCst},
            Mutex, MutexGuard,
        },
        Event,
    },
    task::Later,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
    task::Waker,
    time::Instant,
};

pub(crate) use crate::timers::Alarm;
use crate::{
    source::{
        key::{self, SLOT_BITS},
        Place, Readiness,
    },
    timers::Timers,
};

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

    fn wait(&self, is_parked: impl Fn() -> bool, deadline: Option<Instant>, _: &mut Scratch) {
        let limit = deadline.map(|due| due.saturating_duration_since(sys::time::now()));
        let mut guard = self.lock.lock().unwrap();
        while is_parked() {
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
    fn wait(&self, is_parked: impl Fn() -> bool, deadline: Option<Instant>, scratch: &mut Scratch) {
        while is_parked() {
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

pub(crate) type Descriptors = Arc<Mutex<BTreeSet<i32>>>;

struct Sources {
    live: Slab<(u64, Arc<Readiness>, Use, Option<i32>)>,
    /// The number of the last one. A number comes again after [`key::NUMBERS`] others. So a stale key
    /// reaches a new source only if a worker kept its event for that long. That costs operations
    /// a try for nothing.
    next: u64,
}

/// Neighbours on one cache line would slow each other down.
#[repr(align(128))]
struct OwnLine<T>(T);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Worker,
    #[cfg(not(ritsu_model))]
    Local,
    #[cfg(not(ritsu_model))]
    Foreign,
}

pub(crate) struct Driver {
    pub(crate) kind: Kind,
    /// Who sleeps, and who waits in the queue.
    pub(crate) duty: Duty,
    queue: Queue,
    sources: Mutex<Sources>,
    descriptors: Option<Descriptors>,
    timers: Timers<Use>,
    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    alarm_lookout: Option<Arc<crate::runtime::Lookout>>,
    bells: Box<[OwnLine<Bell>]>,
    lookout_calling: AtomicBool,
    closed: AtomicBool,
    /// Where sources went on after this was closed, by their keys here.
    moved: Mutex<BTreeMap<u64, Arc<Place>>>,
}

/// Memory that one worker uses again and again.
pub(crate) struct Scratch {
    #[cfg(feature = "counters")]
    capacity: usize,
    raw: Buffer,
    events: Vec<Event>,
    returned_events: bool,
    wakers: Vec<Waker>,
    #[cfg(feature = "runtime-debug")]
    readiness_wakes: usize,
    #[cfg(feature = "runtime-debug")]
    observed_readiness: bool,
}
impl Scratch {
    pub(crate) fn new(events: usize) -> Self {
        Self {
            #[cfg(feature = "counters")]
            capacity: events,
            raw: Queue::buffer(events),
            events: Vec::new(),
            returned_events: false,
            wakers: Vec::new(),
            #[cfg(feature = "runtime-debug")]
            readiness_wakes: 0,
            #[cfg(feature = "runtime-debug")]
            observed_readiness: false,
        }
    }

    #[cfg(feature = "runtime-debug")]
    pub(crate) fn deliver_traced(&mut self) {
        use crate::debug::{self, Event};
        if self.observed_readiness {
            let _source = debug::from(Event::Readiness, 0);
            debug::event(Event::Readiness);
            for waker in self.wakers.drain(..self.readiness_wakes) {
                crate::task::call(waker);
            }
        }
        if !self.wakers.is_empty() {
            let _source = debug::from(Event::Timer, 0);
            debug::event(Event::Timer);
            crate::task::deliver(&mut self.wakers);
        }
    }

    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    pub(crate) fn pending_wakers(&mut self) -> &mut Vec<Waker> {
        &mut self.wakers
    }
}

impl Driver {
    pub(crate) fn new(workers: usize, duty: Duty) -> io::Result<Self> {
        Self::build(Kind::Worker, workers, workers, duty)
    }

    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    pub(crate) fn with_alarm_lookout(mut self, lookout: Arc<crate::runtime::Lookout>) -> Self {
        self.alarm_lookout = Some(lookout);
        self
    }

    pub(crate) fn owned(duty: Duty, descriptors: Descriptors) -> io::Result<Self> {
        let mut driver = Self::build(Kind::Worker, 0, 0, duty)?;
        driver.descriptors = Some(descriptors);
        Ok(driver)
    }

    #[cfg(not(ritsu_model))]
    pub(crate) fn single(kind: Kind) -> io::Result<Self> {
        Self::build(kind, 1, 0, Duty::new(1, false).0)
    }

    fn build(kind: Kind, workers: usize, bells: usize, duty: Duty) -> io::Result<Self> {
        Ok(Self {
            kind,
            duty,
            queue: Queue::new()?,
            sources: Mutex::new(Sources {
                live: Slab::default(),
                next: 0,
            }),
            descriptors: None,
            timers: Timers::new(workers),
            #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
            alarm_lookout: None,
            bells: (0..bells)
                .map(|_| Bell::new().map(OwnLine))
                .collect::<io::Result<_>>()?,
            lookout_calling: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            moved: Mutex::default(),
        })
    }

    pub(crate) fn moved(&self) -> MutexGuard<'_, BTreeMap<u64, Arc<Place>>> {
        self.moved.lock().unwrap()
    }

    fn sources(&self) -> MutexGuard<'_, Sources> {
        lock_counted(&self.sources, Count::SourceLocks, Count::SourcesContended)
    }

    /// Deliver what `wait` returned, then the timers that are due. Wakers run without
    /// a lock.
    pub(crate) fn deliver(&self, scratch: &mut Scratch) {
        self.collect(scratch, false);
        self.attend_if_calling();
        #[cfg(feature = "replacement-candidate")]
        let _delivery = crate::runtime::delivering(&scratch.wakers);
        #[cfg(feature = "runtime-debug")]
        scratch.deliver_traced();
        #[cfg(not(feature = "runtime-debug"))]
        crate::task::deliver(&mut scratch.wakers);
    }

    // The caller excludes park and driver retirement until the wakers are detached.
    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    pub(crate) fn rescue<'a>(&self, scratch: &'a mut Scratch) -> &'a mut Vec<Waker> {
        self.look_owned(scratch);
        #[cfg(feature = "counters")]
        crate::metrics::add(43, scratch.events.len() as u64);
        self.collect(scratch, true);
        &mut scratch.wakers
    }

    pub(crate) fn collect(&self, scratch: &mut Scratch, gated: bool) {
        #[cfg(feature = "runtime-debug")]
        {
            scratch.observed_readiness = scratch.returned_events || !scratch.events.is_empty();
        }
        scratch.returned_events = false;
        if !scratch.events.is_empty() {
            #[cfg(feature = "counters")]
            crate::metrics::useful();
            // Under the lock, because a reference of its own could be the last one after it. Then the waker
            // of the other side would be dropped here, which is code of a user, before the wakes of this
            // batch. `set` only moves wakers and neither calls nor drops one.
            let sources = self.sources();
            for event in scratch.events.drain(..) {
                let slot = key::slot(event.key);
                match sources.live.get(slot) {
                    Some((number, source, _, _)) if key::matches(event.key, *number) => {
                        #[cfg(all(test, not(ritsu_model), unix, not(miri)))]
                        removal::after_lookup(source);
                        source.set(&event, &mut scratch.wakers);
                    }
                    // The source was removed after the kernel reported it.
                    _ => {}
                }
            }
            // A second collect before delivery must not extend this prefix into timers.
            #[cfg(feature = "runtime-debug")]
            {
                scratch.readiness_wakes = scratch.wakers.len();
            }
        }
        self.collect_timers(scratch, gated);
    }

    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    pub(crate) fn rescue_alarms(&self, scratch: &mut Scratch) -> Option<Instant> {
        self.collect_timers(scratch, true);
        self.timers.first()
    }

    fn collect_timers(&self, scratch: &mut Scratch, gated: bool) {
        let end = |one| self.duty.remove(one);
        #[cfg(feature = "counters")]
        let before = scratch.wakers.len();
        if gated {
            self.timers.take_batch(&mut scratch.wakers, end);
        } else {
            self.timers.take_due(&mut scratch.wakers, end);
        }
        #[cfg(feature = "counters")]
        if !scratch.wakers.is_empty() {
            crate::metrics::useful();
            crate::metrics::lookout_timers(scratch.wakers.len() - before);
        }
    }

    pub(crate) fn interrupt(&self) {
        self.queue.notify();
    }

    #[cfg(not(ritsu_model))]
    pub(crate) fn poll_once(&self, scratch: &mut Scratch, look: bool) {
        if look {
            if self.duty.is_used() {
                self.queue
                    .wait(&mut scratch.raw, &mut scratch.events, true, || None, None);
            }
        } else {
            self.wait(0, true, None, scratch);
        }
        self.deliver(scratch);
    }

    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    pub(crate) fn lookout_calling(&self, calling: bool) {
        self.lookout_calling
            .store(calling, sys::sync::atomic::Ordering::Release);
        if calling {
            // Either attendance sees the released role/search, or its holder sees this store.
            sys::sync::atomic::fence(SeqCst);
            self.attend(None);
        }
    }

    pub(crate) fn attend_if_calling(&self) {
        if self.lookout_calling.load(SeqCst) {
            self.attend(None);
        }
    }

    /// Call a sleeper if there can be events and nobody waits for them. `by` comes from the one
    /// who added a source or a timer.
    pub(crate) fn attend(&self, mut by: Option<Attend>) {
        if self.duty.needs_waiter(&mut by) {
            count(Count::Handovers, 1);
            if let Some(call) = self.duty.call(&mut by) {
                count(Count::Calls, 1);
                self.wake(call);
            }
        }
    }

    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    fn begin_event_wait(&self) {
        if let Some(lookout) = &self.alarm_lookout {
            lookout.begin_event_wait();
        }
    }

    #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
    fn end_event_wait(&self, scratch: &mut Scratch) {
        if let Some(lookout) = &self.alarm_lookout {
            lookout.end_event_wait(|| {
                let first = self.timers.first();
                if first.is_some_and(|due| due <= sys::time::now()) {
                    let had_events = !scratch.events.is_empty();
                    self.collect(scratch, true);
                    scratch.returned_events = had_events;
                    self.timers.first()
                } else {
                    first
                }
            });
        }
    }

    #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
    pub(crate) fn split_wait(&self) -> io::Result<std::os::fd::OwnedFd> {
        self.queue.split_wait()
    }

    #[cfg(all(feature = "few-cpus", target_os = "linux", not(ritsu_model)))]
    pub(crate) fn wait_private(
        &self,
        park: &std::os::fd::OwnedFd,
        limit: Option<Instant>,
        scratch: &mut Scratch,
    ) {
        self.begin_event_wait();
        self.queue.wait_private(
            park,
            &mut scratch.raw,
            || self.timers.first(),
            limit,
            self.descriptors.is_some(),
        );
        self.look_owned(scratch);
        self.end_event_wait(scratch);
    }

    /// Wait in the queue, or for the bell of this worker, until it is rung, an event comes or a
    /// timer or the limit is due.
    pub(crate) fn wait(
        &self,
        worker: usize,
        in_queue: bool,
        limit: Option<Instant>,
        scratch: &mut Scratch,
    ) {
        #[cfg(feature = "runtime-debug")]
        crate::debug::event(crate::debug::Event::Park);
        if in_queue {
            // A timer that is added later and is due earlier moves the alarm or sets the token.
            let (raw, events) = (&mut scratch.raw, &mut scratch.events);
            let first = || self.timers.first();
            #[cfg(all(not(ritsu_model), target_os = "linux", feature = "own-event-queues"))]
            if self.descriptors.is_some() {
                self.queue.wait_owned(raw, events, first(), limit);
                #[cfg(feature = "counters")]
                crate::metrics::fetched(events.len(), scratch.capacity);
                return;
            }
            #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
            self.begin_event_wait();
            self.queue.wait(raw, events, false, first, limit);
            #[cfg(feature = "counters")]
            crate::metrics::fetched(events.len(), scratch.capacity);
            #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
            self.end_event_wait(scratch);
        } else {
            let is_parked = || self.duty.is_parked(worker);
            self.bells[worker].0.wait(is_parked, limit, scratch);
        }
    }

    #[cfg(feature = "counters")]
    pub(crate) fn before_wait(&self, events: bool, limit: Option<Instant>) {
        let timer = events
            && self
                .timers
                .first()
                .is_some_and(|due| limit.is_none_or(|end| due <= end));
        crate::metrics::sleep(events, timer, limit.is_some());
    }

    #[cfg(feature = "counters")]
    pub(crate) fn after_wait(
        &self,
        scratch: &Scratch,
        limit: Option<Instant>,
        stopping: bool,
        queued: bool,
    ) {
        use crate::metrics::{wake, Wake};
        wake(if stopping {
            Wake::Stop
        } else if scratch.returned_events || !scratch.events.is_empty() {
            Wake::Event
        } else if self.has_events(scratch) {
            Wake::Timer
        } else if queued {
            Wake::Task
        } else if limit.is_some_and(|end| sys::time::now() >= end) {
            Wake::Look
        } else {
            Wake::Spare
        });
    }

    /// Whether the last wait has brought an event, or a timer is due.
    pub(crate) fn has_events(&self, scratch: &Scratch) -> bool {
        scratch.returned_events
            || !scratch.events.is_empty()
            || !scratch.wakers.is_empty()
            || self
                .timers
                .first()
                .is_some_and(|due| due <= sys::time::now())
    }

    pub(crate) fn ring(&self, ring: RingAt) {
        if ring.in_queue {
            self.queue.notify();
        } else {
            self.bells[ring.worker].0.ring();
        }
    }

    pub(crate) fn wake(&self, call: Wake) {
        if let Some(ring) = self.duty.wake(call) {
            self.ring(ring);
        }
    }

    pub(crate) fn unpark(&self, worker: usize) {
        if let Some(ring) = self.duty.notify(worker) {
            self.ring(ring);
        }
    }

    /// Deliver what is there without waiting, unless somebody waits for it already.
    /// Returns whether it did. Then the caller delivers what came.
    #[must_use]
    pub(crate) fn look(&self, me: &mut Me, scratch: &mut Scratch) -> bool {
        if !self.duty.take_role(me) {
            #[cfg(feature = "counters")]
            crate::metrics::add(66, 1);
            return false;
        }
        self.queue
            .wait(&mut scratch.raw, &mut scratch.events, true, || None, None);
        self.duty.end_role(me);
        #[cfg(feature = "counters")]
        crate::metrics::fetched(scratch.events.len(), scratch.capacity);
        true
    }

    pub(crate) fn look_owned(&self, scratch: &mut Scratch) {
        self.queue
            .wait(&mut scratch.raw, &mut scratch.events, true, || None, None);
        #[cfg(feature = "counters")]
        crate::metrics::fetched(scratch.events.len(), scratch.capacity);
    }

    /// Returns the key of the source.
    pub(crate) fn add(
        &self,
        readiness: Arc<Readiness>,
        register: impl FnOnce(&Queue, u64) -> io::Result<()>,
    ) -> io::Result<u64> {
        self.add_with_limit(readiness, register, 1 << SLOT_BITS)
    }

    fn add_with_limit(
        &self,
        readiness: Arc<Readiness>,
        register: impl FnOnce(&Queue, u64) -> io::Result<()>,
        limit: u32,
    ) -> io::Result<u64> {
        let mut sources = self.sources();
        if self.closed.load(SeqCst) {
            return Err(io::Error::other("the runtime has ended"));
        }
        let number = key::next(sources.next);
        if !sources.live.has_room(limit) {
            return Err(io::Error::other("too many sources"));
        }
        sources.next = number;
        let (one, by) = self.duty.add();
        let slot = sources.live.insert((number, readiness, one, None));
        drop(sources);
        let key = key::encode(number, slot);
        let registered = register(&self.queue, key);
        if registered.is_err() {
            self.remove(key);
        }
        if !self.bells.is_empty() {
            self.attend(Some(by));
        }
        registered.map(|()| key)
    }

    /// The kernel rejects a duplicate only within one queue. Reserve native
    /// descriptor numbers across the joined queues, after winning the Io's place.
    pub(crate) fn reserve(
        &self,
        key: u64,
        descriptor: impl FnOnce() -> Option<i32>,
    ) -> io::Result<()> {
        if let Some(descriptors) = &self.descriptors {
            let Some(fd) = descriptor() else {
                return Ok(());
            };
            if !descriptors.lock().unwrap().insert(fd) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            self.sources()
                .live
                .get_mut(key::slot(key))
                .expect("registering source")
                .3 = Some(fd);
        }
        Ok(())
    }

    /// For a source whose descriptor nobody else has. The kernel forgets it at the close.
    pub(crate) fn remove(&self, key: u64) {
        self.remove_with(key, |_| ());
    }

    /// `forget` tells the queue. **Call this before the descriptor is closed or handed out.** The
    /// kernel finds an entry by the descriptor and the open file, so it cannot be deleted later. If
    /// the file lives on in a duplicate, its events would wake a worker for nothing.
    pub(crate) fn remove_with(&self, key: u64, forget: impl FnOnce(&Queue)) {
        let slot = key::slot(key);
        let removed = {
            let mut sources = self.sources();
            if !matches!(sources.live.get(slot), Some((number, _, _, _)) if key::matches(key, *number))
            {
                return;
            }
            sources.live.remove(slot)
        };
        if let Some((_, _, one, descriptor)) = removed {
            forget(&self.queue);
            if let Some(fd) = descriptor {
                self.descriptors
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .remove(&fd);
            }
            self.duty.remove(one);
        }
    }

    #[cfg(feature = "replacement-candidate")]
    pub(crate) fn has_alarm_lookout(&self) -> bool {
        self.alarm_lookout.is_some()
    }

    #[cfg(feature = "replacement-candidate")]
    pub(crate) fn cover_first(&self) {
        if let Some(lookout) = &self.alarm_lookout {
            if let Some(due) = self.timers.first() {
                lookout.enroll_alarm(due, || self.attend(None));
            }
        }
    }

    /// Wake at `due`. Each new store minimum must reach the current waiter.
    pub(crate) fn alarm(&self, current: Option<usize>, due: Instant, waker: Waker) -> Alarm {
        #[cfg(feature = "replacement-candidate")]
        let deferred = current.is_some() && crate::runtime::defer_alarm(self, &waker);
        let mut by = None;
        let (alarm, first) = self.timers.add(current, due, waker, || {
            let (one, attend) = self.duty.add();
            by = Some(attend);
            one
        });
        if self.bells.is_empty() {
            // Only the process fallback gets alarms from another thread.
            if first && current.is_none() {
                self.queue.notify();
            }
            return alarm;
        }
        if let Some(waiter) = crate::timers::deadline::hasten(first, current, || self.duty.waiter())
        {
            if !self.queue.set_alarm(|| self.timers.first()) {
                self.unpark(waiter);
            }
        }
        #[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
        if let Some(lookout) = &self.alarm_lookout {
            #[cfg(feature = "replacement-candidate")]
            if deferred {
                return alarm;
            } else if first && current.is_none() {
                // An outside registrar cannot take the event role on its next turn.
                self.attend(by);
                lookout.enroll_alarm(due, || {});
                return alarm;
            } else if !first && crate::runtime::deferred_here() {
                // Only this turn can have deferred an earlier minimum of this store.
                self.cover_first();
            }
            if first {
                lookout.enroll_alarm(due, || self.attend(by));
            }
            return alarm;
        }
        // Without a lookout deadline, keep the original route to a worker.
        if by.is_some() {
            self.attend(by);
        }
        alarm
    }

    /// Replace the waker. Returns false if the timer has fired.
    pub(crate) fn renew(&self, alarm: Alarm, waker: &Waker) -> bool {
        // Publish independent cover before a new observer can replace a self wake.
        #[cfg(feature = "replacement-candidate")]
        self.cover_first();
        self.timers.renew(alarm, waker)
    }

    pub(crate) fn cancel(&self, alarm: Alarm) {
        if let Some(one) = self
            .timers
            .cancel(alarm, cfg!(feature = "replacement-candidate"))
        {
            self.duty.remove(one);
        }
    }

    #[cfg(ritsu_model)]
    pub(crate) fn describe(&self, worker: usize) -> String {
        self.duty.describe_seat(worker)
    }

    pub(crate) fn count_sources(&self) -> usize {
        self.sources().live.iter().count()
    }

    pub(crate) fn count_timers(&self) -> usize {
        self.timers.len()
    }

    /// How late the first timer is, if its time has passed.
    #[cfg(not(ritsu_model))]
    pub(crate) fn overdue(&self) -> Option<std::time::Duration> {
        let late = sys::time::now().checked_duration_since(self.timers.first()?)?;
        (!late.is_zero()).then_some(late)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(SeqCst)
    }

    /// Nobody waits in the queue any more. The result wakes everything, so that it can see that.
    pub(crate) fn close(&self) -> Later {
        self.closed.store(true, SeqCst);
        let sources: Vec<_> = {
            let sources = self.sources();
            sources
                .live
                .iter()
                .map(|(_, source, _, _)| source.clone())
                .collect()
        };
        // A reference here can be the last one, but `set` leaves no waker behind: it takes those of both
        // sides, and nobody waits after `closed`.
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
            source.set(&event, &mut wakers);
        }
        wakers.into_iter().collect()
    }
}

#[cfg(all(test, not(ritsu_model)))]
#[path = "driver_tests.rs"]
mod driver_tests;

#[cfg(all(test, not(ritsu_model), unix, not(miri)))]
#[path = "removal_tests.rs"]
mod removal;

#[cfg(all(test, not(ritsu_model)))]
mod tests {
    use super::*;

    #[test]
    fn a_source_without_a_slot_is_an_error() {
        let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
        let add = || driver.add_with_limit(Arc::default(), |_, _| Ok(()), 1);
        let first = add().unwrap();
        assert!(driver
            .add_with_limit(Arc::default(), |_, _| unreachable!(), 1)
            .is_err());
        assert_eq!(driver.count_sources(), 1);
        driver.remove(first);
        let next = add().unwrap();
        assert_ne!(first, next);
        driver.remove(next);
        assert_eq!(driver.count_sources(), 0);
    }

    /// So whoever drops the last reference to a source after that runs no code of a user.
    #[test]
    fn a_closed_driver_leaves_no_waker_in_a_source() {
        use crate::readiness::Side::{Read, Write};
        use std::sync::atomic::AtomicUsize;
        struct Calls(AtomicUsize);
        impl std::task::Wake for Calls {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, SeqCst);
            }
        }
        let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
        let (source, waiter) = (
            Arc::<Readiness>::default(),
            Arc::new(Calls(AtomicUsize::new(0))),
        );
        driver.add(source.clone(), |_, _| Ok(())).unwrap();
        for side in [Read, Write] {
            assert!(source.wait_alone(side, waiter.clone().into()));
            assert!(source.wait(side, &mut None, waiter.clone().into()));
        }
        driver.close().run();
        assert_eq!(waiter.0.load(SeqCst), 4);
        for side in [Read, Write] {
            let seen = source.may_try(side).unwrap();
            assert!(
                !seen.trusts_short(),
                "a short transfer would let it wait again"
            );
            assert!(!source.wait_alone(side, waiter.clone().into()));
        }
        assert_eq!(Arc::strong_count(&waiter), 1);
    }

    #[test]
    fn sources_can_be_added_after_the_last_number() {
        let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
        driver.sources().next = (1 << (64 - SLOT_BITS)) - 4;
        let mut numbers = Vec::new();
        for _ in 0..8 {
            let key = driver.add(Arc::default(), |_, _| Ok(())).unwrap();
            driver.remove(key);
            let number = key >> SLOT_BITS;
            assert!(!numbers.contains(&number));
            numbers.push(number);
        }
        // With the last slot it would be the key of the bell.
        assert!(!numbers.contains(&(u64::MAX >> SLOT_BITS)));
        assert_eq!(driver.count_sources(), 0);
    }
}
