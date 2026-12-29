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

impl Lookout {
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
            #[cfg(feature = "counters")]
            crate::metrics::add(76, 1);
            let due = self.next(sys::time::now());
            #[cfg(feature = "counters")]
            crate::metrics::add(78, 1);
            if !self.outer.set_alarm(|| Some(due)) {
                self.outer.notify();
            }
            // A second worker can enter user code as soon as it sees false.
            self.resting.store(false, SeqCst);
        }
    }

    pub(crate) fn stop(&self) {
        // Pair with the check under the lock in caller.
        drop(self.calls.lock().unwrap());
        self.ready.notify_all();
        self.outer.notify();
    }
}
