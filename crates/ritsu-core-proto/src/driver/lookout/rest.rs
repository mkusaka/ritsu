//! The handshake between an all-asleep sample and a departing worker.
use super::*;

// Keep turns across sleep: a complete reply can fit between two scans.
#[derive(Default)]
pub(super) struct Inspection {
    pub(super) turn: u32,
    awake: bool,
}

impl Inspection {
    pub(super) fn sample(
        &mut self,
        awake: bool,
        (turn, waiting): (u32, bool),
        quiet: &mut Instant,
        now: Instant,
    ) -> (bool, bool) {
        let stalled = awake && self.awake && self.turn == turn;
        if self.turn != turn || awake {
            *quiet = now;
        }
        *self = Self { turn, awake };
        (stalled, awake && waiting)
    }
}

pub(super) fn quiet_enough(now: Instant, quiet: Instant) -> bool {
    now.saturating_duration_since(quiet) >= Duration::from_millis(50)
}

#[derive(Default)]
pub(super) struct Deadline {
    pub(super) scan: Option<Instant>,
    pub(super) timer: Option<Instant>,
}

impl Deadline {
    fn due(&self) -> Option<Instant> {
        self.scan.into_iter().chain(self.timer).min()
    }
}

impl Lookout {
    // Consume the old deadline BEFORE sampling. A publication after this
    // point can only shorten the new one, even if the scan sees no work.
    pub(super) fn begin(&self, now: Instant) -> bool {
        let mut deadline = self.deadline.lock().unwrap();
        if deadline.scan.is_none_or(|at| now < at) {
            return false;
        }
        deadline.scan = Some(self.next(now));
        true
    }

    pub(super) fn shorten(&self, now: Instant) -> bool {
        let due = now + self.interval.min(Duration::from_micros(700));
        let mut deadline = self.deadline.lock().unwrap();
        if deadline.scan.is_some_and(|at| at <= due) {
            return false;
        }
        deadline.scan = Some(due);
        true
    }

    // Called inside the queue's alarm lock on movable-alarm backends.
    pub(super) fn recheck(&self, timer: Option<Instant>) -> impl Fn() -> Option<Instant> + '_ {
        move || {
            let mut deadline = self.deadline.lock().unwrap();
            deadline.timer = timer;
            deadline.due()
        }
    }

    fn ring(&self) {
        #[cfg(feature = "counters")]
        crate::metrics::add(78, 1);
        if !self.outer.set_alarm(|| self.deadline.lock().unwrap().due()) {
            self.outer.notify();
        }
        #[cfg(feature = "counters")]
        if self.resting.load(SeqCst) {
            crate::metrics::add(76, 1);
        }
        self.resting.store(false, SeqCst);
    }

    pub(super) fn publish(&self, now: Instant) {
        // Serialize through delivery. A second publisher must not return
        // to a blocking poll on the strength of a request not yet sent.
        let _gate = self.rearm.lock().unwrap();
        if self.shorten(now) {
            self.ring();
        }
    }

    pub(super) fn request(&self, work: u64) {
        self.help.fetch_or(work, SeqCst);
    }

    pub(super) fn take(&self, me: usize) -> u64 {
        let others = !(1 << me);
        if self.help.load(SeqCst) & others == 0 {
            return 0;
        }
        self.help.fetch_and(!others, SeqCst) & others
    }

    pub(super) fn next(&self, now: Instant) -> Instant {
        const CENTURY: Duration = Duration::from_secs(100 * 365 * 86_400);
        now.checked_add(self.interval)
            .unwrap_or_else(|| now + CENTURY)
    }

    pub(super) fn rest(&self, still_asleep: impl FnOnce() -> bool) -> bool {
        // An old re-arm must not clear a new rest.
        let _gate = self.rearm.lock().unwrap();
        self.resting.store(true, SeqCst);
        if still_asleep() {
            self.deadline.lock().unwrap().scan = None;
            #[cfg(feature = "counters")]
            crate::metrics::add(75, 1);
            true
        } else {
            self.resting.store(false, SeqCst);
            false
        }
    }

    pub(super) fn awake(&self) {
        if !self.resting.load(SeqCst) {
            return;
        }
        let _gate = self.rearm.lock().unwrap();
        if self.resting.load(SeqCst) {
            self.deadline.lock().unwrap().scan = Some(self.next(sys::time::now()));
            self.ring();
        }
    }

    pub(crate) fn stop(&self) {
        // Pair with the check under the lock in caller.
        drop(self.calls.lock().unwrap());
        self.ready.notify_all();
        self.outer.notify();
    }
}
