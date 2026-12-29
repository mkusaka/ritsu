//! The scan detects stalls; it is not the service interval for a stalled queue.
use super::*;
#[cfg(feature = "counters")]
use crate::metrics::Lookout as Action;
use crate::sys::sync::{atomic::AtomicU64, Condvar};
use std::time::Duration;

pub(super) struct Lookout {
    outer: Queue,
    resting: AtomicBool,
    help: AtomicU64,
    #[cfg(feature = "counters")]
    requested: [crate::sys::sync::atomic::AtomicU32; 64],
    calls: Mutex<VecDeque<Waker>>,
    ready: Condvar,
}
impl Lookout {
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self {
            outer: Queue::new()?,
            resting: AtomicBool::new(false),
            help: AtomicU64::new(0),
            #[cfg(feature = "counters")]
            requested: std::array::from_fn(|_| crate::sys::sync::atomic::AtomicU32::new(0)),
            calls: Mutex::default(),
            ready: Condvar::new(),
        })
    }
    pub(super) fn stop(&self) {
        // Pair with the check under the lock in caller.
        drop(self.calls.lock().unwrap());
        self.ready.notify_all();
        self.outer.notify();
    }
}
impl Driver {
    pub(crate) fn awake(&self) {
        let r = &self.lookout;
        if r.resting.load(SeqCst) && r.resting.swap(false, SeqCst) {
            r.outer.notify();
        }
    }
    pub(crate) fn help(&self, me: usize) -> u64 {
        let help = &self.lookout.help;
        let others = !(1 << me);
        if help.load(Relaxed) & others == 0 {
            return 0;
        }
        help.fetch_and(!others, SeqCst) & others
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
            calls.extend(pending.drain(..));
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
    pub(crate) fn watch(
        &self,
        batch: usize,
        interval: Duration,
        progress: impl Fn(usize) -> (u32, bool),
    ) {
        #[cfg(feature = "counters")]
        let _metrics = crate::metrics::register(usize::MAX);
        let r = &self.lookout;
        let mut prior = vec![None; self.shards.len()];
        let all = u64::MAX >> (64 - prior.len());
        // A snapshot with all bits set can be the gap between two
        // requests. Check for intervening turns before disarming.
        const QUIET_SCANS: usize = 25;
        let mut last_turns = vec![0; prior.len()];
        let mut quiet = 0;
        let mut active = 0;
        let mut scratch = Scratch::new(batch);
        let mut outer = Scratch::new(batch);
        let mut scan = sys::time::now();
        while !self.is_closed() {
            let now = sys::time::now();
            let asleep = self.duty.sleepers();
            if now >= scan {
                count(Count::Looks, 1);
                scan = now + interval;
                let mut stalled = 0;
                let mut unchanged = asleep == all;
                let mut work = 0;
                for (i, last) in prior.iter_mut().enumerate() {
                    let (turn, waiting) = progress(i);
                    unchanged &= last_turns[i] == turn;
                    last_turns[i] = turn;
                    if asleep & (1 << i) != 0 {
                        *last = None;
                        continue;
                    }
                    if last.replace(turn) == Some(turn) {
                        stalled |= 1 << i;
                        if waiting {
                            #[cfg(feature = "counters")]
                            {
                                r.requested[i].store(turn, Relaxed);
                                crate::metrics::requested();
                            }
                            work |= 1 << i;
                        }
                    }
                }
                quiet = if unchanged { quiet + 1 } else { 0 };
                self.subscribe(active ^ stalled, stalled);
                active = stalled;
                if work != 0 {
                    r.help.store(work, SeqCst);
                    if asleep != 0 {
                        self.unpark(asleep.trailing_zeros() as usize);
                        #[cfg(feature = "counters")]
                        Action::Work.record();
                    }
                }
            }
            let mut due = Some(scan);
            if quiet >= QUIET_SCANS && asleep == all {
                quiet = 0;
                // The worker clears its bit then tests resting. One of us
                // sees the other even if it never reached the kernel wait.
                r.resting.store(true, SeqCst);
                if self.duty.sleepers() == all {
                    due = None;
                } else {
                    r.resting.store(false, SeqCst);
                }
            }
            let mut remaining = active;
            while remaining != 0 {
                let i = remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                if self.assist(i, &mut scratch) {
                    due = due.into_iter().chain(self.shards[i].timers.first()).min();
                } else {
                    // The owner is back. Its expired timer or readable descriptor
                    // would make every outer wait return before it can run.
                    active &= !(1 << i);
                    self.subscribe(1 << i, active);
                }
            }
            outer.events.clear();
            r.outer
                .wait(&mut outer.raw, &mut outer.events, false, || due, None);
            #[cfg(feature = "counters")]
            Action::Wake.record();
        }
    }
}
