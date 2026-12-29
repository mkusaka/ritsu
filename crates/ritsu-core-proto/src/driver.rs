//! One queue per worker. Fetch and publish under one shard's gate; claim
//! individual callbacks from the published batch without holding the gate.
use crate::{
    marks::Wake,
    runtime::{count, lock_counted, Count},
    slab::Slab,
    sleep::Duty,
    source::{Place, Readiness, Waiter},
    sys::{
        self,
        events::{Buffer, Queue},
        sync::{
            atomic::{
                AtomicBool, AtomicUsize,
                Ordering::{Relaxed, SeqCst},
            },
            Mutex, MutexGuard,
        },
        Event,
    },
    task::Later,
    timers::{self, Timers},
};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    sync::Arc,
    task::Waker,
    time::Instant,
};
mod lookout;
use lookout::Lookout;

// Low 24 bits name the slot. The serial is unique across shards and
// starts at one (zero belongs to the kernel bell).
const SLOT_BITS: u32 = 24;
const SLOT_MASK: u64 = (1 << SLOT_BITS) - 1;
struct Sources {
    live: Slab<(u64, Arc<Readiness>)>,
    next: u64,
}
#[derive(Clone, Copy)]
pub(crate) struct Alarm(usize, timers::Alarm);

#[repr(align(128))]
struct Shard {
    queue: Queue,
    sources: Mutex<Sources>,
    timers: Timers<()>,
    used: AtomicUsize,
    fetch: Mutex<()>,
    pending: Mutex<VecDeque<Waiter>>,
}

impl Shard {
    fn new(index: usize) -> io::Result<Self> {
        Ok(Self {
            queue: Queue::new()?,
            sources: Mutex::new(Sources {
                live: Slab::default(),
                next: index as u64 + 1,
            }),
            timers: Timers::new(0),
            used: AtomicUsize::new(0),
            fetch: Mutex::new(()),
            pending: Mutex::default(),
        })
    }
    // Only the native epoll and kqueue backends can observe another queue.
    // A model or a timer-only backend services stalled shards on each scan.
    fn observe(&self, _outer: &Queue, _key: u64, _add: bool) {
        #[cfg(all(not(ritsu_model), any(target_os = "linux", target_os = "macos")))]
        _outer.observe(&self.queue, _key, _add);
    }
    fn sources(&self) -> MutexGuard<'_, Sources> {
        lock_counted(&self.sources, Count::SourceLocks, Count::SourcesContended)
    }
    fn gather(&self, scratch: &mut Scratch, look: bool) {
        self.queue.wait(
            &mut scratch.raw,
            &mut scratch.events,
            look,
            || self.timers.first(),
            None,
        );
        #[cfg(feature = "counters")]
        crate::metrics::fetched(scratch.events.len(), scratch.capacity);
        let mut direct = false;
        scratch.received = !scratch.events.is_empty();
        if scratch.received {
            // Borrow through set: a last Arc dropped here could run a waiter's
            // destructor under fetch while the worker still holds a self-wake.
            let sources = self.sources();
            for event in scratch.events.drain(..) {
                if let Some((serial, source)) = sources.live.get((event.key & SLOT_MASK) as u32) {
                    if *serial == event.key >> SLOT_BITS {
                        source.set(&event, |waiter| {
                            direct = waiter.direct;
                            scratch.wakers.push(waiter.waker);
                        });
                    }
                }
            }
        }
        let before = scratch.wakers.len();
        self.timers.take_due(&mut scratch.wakers, |()| {
            self.used.fetch_sub(1, SeqCst);
        });
        scratch.expired = scratch.wakers.len() > before;
        if !scratch.wakers.is_empty() {
            let mut pending = self.pending.lock().unwrap();
            direct &= before == 1 && !scratch.expired && pending.is_empty();
            pending.extend(
                scratch
                    .wakers
                    .drain(..)
                    .map(|waker| Waiter { waker, direct }),
            );
        }
    }
}

pub(crate) struct Driver {
    pub(crate) duty: Duty,
    shards: Box<[Shard]>,
    next: AtomicUsize,
    lookout: Lookout,
    closed: AtomicBool,
    moved: Mutex<BTreeMap<u64, Arc<Place>>>,
}

pub(crate) struct Scratch {
    #[cfg(feature = "counters")]
    capacity: usize,
    raw: Buffer,
    events: Vec<Event>,
    wakers: Vec<Waker>,
    received: bool,
    expired: bool,
}
impl Scratch {
    pub(crate) fn new(events: usize) -> Self {
        Self {
            #[cfg(feature = "counters")]
            capacity: events,
            raw: Queue::buffer(events),
            events: Vec::new(),
            wakers: Vec::new(),
            received: false,
            expired: false,
        }
    }
}
impl Driver {
    pub(crate) fn new(
        workers: usize,
        duty: Duty,
        interval: std::time::Duration,
    ) -> io::Result<Self> {
        Ok(Self {
            duty,
            shards: (0..workers).map(Shard::new).collect::<io::Result<_>>()?,
            next: AtomicUsize::new(0),
            lookout: Lookout::new(interval)?,
            closed: AtomicBool::new(false),
            moved: Mutex::default(),
        })
    }
    pub(crate) fn moved(&self) -> MutexGuard<'_, BTreeMap<u64, Arc<Place>>> {
        self.moved.lock().unwrap()
    }
    pub(crate) fn used(&self, me: usize) -> bool {
        self.shards[me].used.load(SeqCst) != 0
    }
    pub(crate) fn deliver(&self, me: usize, mut select: bool) -> Option<Waker> {
        let pending = &self.shards[me].pending;
        loop {
            let mut queue = pending.lock().unwrap();
            let Waiter { waker, direct } = queue.pop_front()?;
            let last = queue.is_empty();
            drop(queue);
            count(Count::WorkerCallbacks, 1);
            if select && last && direct {
                return Some(waker);
            }
            select = false;
            crate::task::call(waker);
            // Concurrent batches are drained by the lookout or by shutdown.
            if last {
                return None;
            }
        }
    }
    pub(crate) fn wait(
        &self,
        me: usize,
        scratch: &mut Scratch,
        _stopping: bool,
        _queued: impl FnOnce() -> bool,
    ) {
        let shard = &self.shards[me];
        let _gate = shard.fetch.lock().unwrap();
        // A racing helper may have consumed the interrupt before we took
        // the gate. Every task and shutdown interrupt first clears our bit.
        if !self.duty.is_asleep(me) {
            return;
        }
        count(Count::Sleeps, 1);
        #[cfg(feature = "counters")]
        crate::metrics::sleep(true, shard.timers.first().is_some(), false);
        shard.gather(scratch, false);
        #[cfg(feature = "counters")]
        {
            use crate::metrics::{wake, Wake};
            wake(if _stopping {
                Wake::Stop
            } else if scratch.received {
                Wake::Event
            } else if scratch.expired {
                Wake::Timer
            } else if _queued() {
                Wake::Task
            } else {
                Wake::Spare
            });
            if scratch.received || scratch.expired {
                crate::metrics::useful();
            }
        }
    }
    pub(crate) fn wake(&self, call: Wake) {
        self.shards[call.worker].queue.notify();
    }
    pub(crate) fn unpark(&self, worker: usize) {
        if let Some(call) = self.duty.notify(worker) {
            self.wake(call);
        }
    }
    pub(crate) fn look(&self, me: usize, scratch: &mut Scratch) -> bool {
        let shard = &self.shards[me];
        let _gate = shard.fetch.lock().unwrap();
        shard.gather(scratch, true);
        scratch.received || scratch.expired
    }
    pub(crate) fn add(
        &self,
        readiness: Arc<Readiness>,
        register: impl FnOnce(&Queue, u64) -> io::Result<()>,
    ) -> io::Result<u64> {
        let index = self.next.fetch_add(1, Relaxed) % self.shards.len();
        let shard = &self.shards[index];
        let mut sources = shard.sources();
        if self.is_closed() {
            return Err(io::Error::other("the runtime has ended"));
        }
        let serial = sources.next;
        assert!(serial < 1 << (64 - SLOT_BITS), "source numbers are used up");
        sources.next += self.shards.len() as u64;
        shard.used.fetch_add(1, SeqCst);
        let slot = sources.live.insert((serial, readiness));
        drop(sources);
        assert!(slot < 1 << SLOT_BITS, "too many sources");
        let key = serial << SLOT_BITS | u64::from(slot);
        let registered = register(&shard.queue, key);
        if registered.is_err() {
            self.remove(key);
        }
        registered.map(|()| key)
    }
    pub(crate) fn remove(&self, key: u64) {
        self.remove_with(key, |_| ());
    }
    pub(crate) fn remove_with(&self, key: u64, forget: impl FnOnce(&Queue)) {
        let serial = key >> SLOT_BITS;
        let shard = &self.shards[((serial - 1) % self.shards.len() as u64) as usize];
        let slot = (key & SLOT_MASK) as u32;
        let mut sources = shard.sources();
        if sources.live.get(slot).is_some_and(|(id, _)| *id == serial) {
            let removed = sources.live.remove(slot);
            drop(sources);
            forget(&shard.queue);
            shard.used.fetch_sub(1, SeqCst);
            drop(removed);
        }
    }
    pub(crate) fn alarm(&self, current: Option<usize>, due: Instant, waker: Waker) -> Alarm {
        let index = current.unwrap_or(0);
        let shard = &self.shards[index];
        let (alarm, first) = shard.timers.add(None, due, waker, || {
            shard.used.fetch_add(1, SeqCst);
        });
        if first && current.is_none() && !shard.queue.set_alarm(|| shard.timers.first()) {
            shard.queue.notify();
        }
        Alarm(index, alarm)
    }
    pub(crate) fn renew(&self, alarm: Alarm, waker: &Waker) -> bool {
        self.shards[alarm.0].timers.renew(alarm.1, waker)
    }
    pub(crate) fn cancel(&self, alarm: Alarm) {
        let shard = &self.shards[alarm.0];
        if shard.timers.cancel(alarm.1).is_some() {
            shard.used.fetch_sub(1, SeqCst);
        }
    }
    #[cfg(ritsu_model)]
    pub(crate) fn describe(&self, worker: usize) -> String {
        self.duty.describe_seat(worker)
    }
    pub(crate) fn count_sources(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.sources().live.iter().count())
            .sum()
    }
    pub(crate) fn count_timers(&self) -> usize {
        self.shards.iter().map(|s| s.timers.len()).sum()
    }
    #[cfg(not(ritsu_model))]
    pub(crate) fn overdue(&self) -> Option<std::time::Duration> {
        let first = self.shards.iter().filter_map(|s| s.timers.first()).min()?;
        let late = sys::time::now().checked_duration_since(first)?;
        (!late.is_zero()).then_some(late)
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(SeqCst)
    }
    pub(crate) fn close(&self) -> Later {
        self.closed.store(true, SeqCst);
        self.lookout.stop();
        let mut wakers = Vec::new();
        for shard in &self.shards {
            let _gate = shard.fetch.lock().unwrap();
            wakers.extend(
                shard
                    .pending
                    .lock()
                    .unwrap()
                    .drain(..)
                    .map(|waiter| waiter.waker),
            );
            shard.timers.take_all(&mut wakers);
            let sources: Vec<_> = shard
                .sources()
                .live
                .iter()
                .map(|(_, source)| source.clone())
                .collect();
            for source in sources {
                let event = Event {
                    key: 0,
                    readable: true,
                    writable: true,
                    closed: true,
                    urgent: false,
                };
                source.set(&event, |waiter| wakers.push(waiter.waker));
            }
        }
        wakers.into_iter().collect()
    }
}

#[cfg(all(test, not(ritsu_model)))]
mod tests {
    use super::*;

    #[test]
    fn one_producer_rotates_and_stale_keys_cannot_remove_replacements() {
        let driver = Driver::new(3, Duty::new(3).0, std::time::Duration::ZERO).unwrap();
        let add = |index: usize| {
            driver
                .add(Arc::default(), |queue, _| {
                    assert!(std::ptr::eq(queue, &driver.shards[index].queue));
                    Ok(())
                })
                .unwrap()
        };
        let old = add(0);
        driver.remove(old);
        let keys = [add(1), add(2), add(0)];
        assert_ne!(old, keys[2]);
        driver.remove_with(old, |_| panic!("stale removal"));
        assert_eq!(driver.count_sources(), 3);
        for key in keys {
            driver.remove(key);
        }
        let error = driver.add(Arc::default(), |_, _| Err(io::Error::other("registration")));
        assert!(error.is_err());
        assert_eq!(driver.count_sources(), 0);
        assert!((0..3).all(|i| !driver.used(i)));
    }
}
