//! The scan detects stalls; it is not the service interval for a stalled queue.
use super::*;
#[cfg(feature = "counters")]
use crate::metrics::Lookout as Action;
use crate::sys::sync::{atomic::AtomicU64, Condvar};
use std::time::Duration;
mod rest;

pub(super) struct Lookout {
    outer: Queue,
    interval: Duration,
    resting: AtomicBool,
    rearm: Mutex<()>,
    deadline: Mutex<rest::Deadline>,
    help: AtomicU64,
    #[cfg(feature = "counters")]
    requested: [crate::sys::sync::atomic::AtomicU32; 64],
    calls: Mutex<VecDeque<Waker>>,
    ready: Condvar,
}
impl Lookout {
    pub(super) fn new(interval: Duration) -> io::Result<Self> {
        Ok(Self {
            interval,
            outer: Queue::new()?,
            resting: AtomicBool::new(false),
            rearm: Mutex::new(()),
            deadline: Mutex::new(rest::Deadline {
                scan: Some(sys::time::now()),
                timer: None,
            }),
            help: AtomicU64::new(0),
            #[cfg(feature = "counters")]
            requested: std::array::from_fn(|_| crate::sys::sync::atomic::AtomicU32::new(0)),
            calls: Mutex::default(),
            ready: Condvar::new(),
        })
    }
}
impl Driver {
    pub(crate) fn cover(&self) {
        if !self.lookout.interval.is_zero() {
            count(Count::CoverLocks, 2);
            self.lookout.publish(sys::time::now());
        }
    }
    pub(crate) fn awake(&self) {
        self.lookout.awake();
    }
    pub(crate) fn help(&self, me: usize) -> u64 {
        self.lookout.take(me)
    }
    // A later scan can refresh a hint. Compare with the latest request,
    // not a later observation of progress that did not request a steal.
    #[cfg(feature = "counters")]
    pub(crate) fn requested_turn(&self, worker: usize) -> u32 {
        self.lookout.requested[worker].load(Relaxed)
    }
    pub(crate) fn caller(&self) {
        let r = &self.lookout;
        loop {
            let mut calls = r.calls.lock().unwrap();
            while calls.is_empty() {
                if self.is_closed() {
                    return;
                }
                calls = r.ready.wait(calls).unwrap();
            }
            let one = calls.pop_front().unwrap();
            drop(calls);
            crate::task::call(one);
        }
    }
    fn assist(&self, index: usize, scratch: &mut Scratch) -> bool {
        let shard = &self.shards[index];
        let Ok(_gate) = shard.fetch.try_lock() else {
            return false;
        };
        if self.is_closed() || self.duty.is_asleep(index) {
            return false;
        }
        shard.gather(scratch, true);
        #[cfg(feature = "counters")]
        {
            if scratch.received {
                Action::Events.record();
            }
            if scratch.expired {
                Action::Timers.record();
            }
        }
        let mut pending = shard.pending.lock().unwrap();
        if !pending.is_empty() {
            let r = &self.lookout;
            let mut calls = r.calls.lock().unwrap();
            if self.is_closed() {
                return false;
            }
            calls.extend(pending.drain(..).map(|waiter| waiter.waker));
            drop(calls);
            r.ready.notify_all();
        }
        true
    }
    fn subscribe(&self, mut changed: u64, wanted: u64) {
        while changed != 0 {
            let i = changed.trailing_zeros() as usize;
            changed &= changed - 1;
            self.shards[i].observe(&self.lookout.outer, i as u64 + 1, wanted & (1 << i) != 0);
        }
    }
    pub(crate) fn watch(&self, batch: usize, progress: impl Fn(usize) -> (u32, bool)) {
        #[cfg(feature = "counters")]
        let _metrics = crate::metrics::register(usize::MAX);
        let r = &self.lookout;
        let mut prior: Vec<_> = self
            .shards
            .iter()
            .map(|_| rest::Inspection::default())
            .collect();
        let all = u64::MAX >> (64 - prior.len());
        let mut active = 0;
        let mut scratch = Scratch::new(batch);
        let mut outer = Scratch::new(batch);
        let mut quiet = sys::time::now();
        while !self.is_closed() {
            let now = sys::time::now();
            let sample = r.begin(now);
            let asleep = self.duty.sleepers();
            if sample {
                count(Count::Looks, 1);
                let mut retry = false;
                let mut stalled = 0;
                let mut work = 0;
                for (i, last) in prior.iter_mut().enumerate() {
                    let current = progress(i);
                    retry |= current.1;
                    let (stuck, waiting) =
                        last.sample(asleep & (1 << i) == 0, current, &mut quiet, now);
                    if stuck {
                        stalled |= 1 << i;
                    }
                    if waiting {
                        #[cfg(feature = "counters")]
                        {
                            r.requested[i].store(current.0, Relaxed);
                            crate::metrics::requested();
                        }
                        work |= 1 << i;
                    }
                }
                // A lone poll can block with an empty queue. Confirm it before the slow scan.
                if retry || (asleep | stalled) != all {
                    r.shorten(now);
                }
                self.subscribe(active ^ stalled, stalled);
                active = stalled;
                if work != 0 {
                    r.request(work);
                    if asleep != 0 {
                        self.unpark(asleep.trailing_zeros() as usize);
                        #[cfg(feature = "counters")]
                        Action::Work.record();
                    }
                }
            }
            let mut timer = None;
            if sample && asleep == all && rest::quiet_enough(now, quiet) {
                // The worker clears its bit then tests resting. One of us
                // sees the other even if it never reached the kernel wait.
                // A short turn may already have set its sleep bit again.
                r.rest(|| {
                    self.duty.sleepers() == all
                        && prior
                            .iter()
                            .enumerate()
                            .all(|(i, last)| progress(i) == (last.turn, false))
                });
            }
            let mut remaining = active;
            while remaining != 0 {
                let i = remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                if self.assist(i, &mut scratch) {
                    timer = timer.into_iter().chain(self.shards[i].timers.first()).min();
                } else {
                    // The owner is back. Its expired timer or readable descriptor
                    // would make every outer wait return before it can run.
                    active &= !(1 << i);
                    self.subscribe(1 << i, active);
                }
            }
            outer.events.clear();
            r.outer.wait(
                &mut outer.raw,
                &mut outer.events,
                false,
                r.recheck(timer),
                None,
            );
            #[cfg(feature = "counters")]
            Action::Wake.record();
        }
    }
}
