//! The handshake between an all-asleep sample and a departing worker.
use super::*;

impl Lookout {
    pub(super) fn next(&self, now: Instant) -> Instant {
        now + self.interval
    }

    pub(super) fn rest(&self, still_asleep: impl FnOnce() -> bool) -> bool {
        self.resting.store(true, SeqCst);
        if still_asleep() {
            true
        } else {
            self.resting.store(false, SeqCst);
            false
        }
    }

    pub(super) fn awake(&self) {
        if self.resting.load(SeqCst) && self.resting.swap(false, SeqCst) {
            #[cfg(feature = "counters")]
            crate::metrics::add(76, 1);
            let due = self.next(sys::time::now());
            if !self.outer.set_alarm(|| Some(due)) {
                self.outer.notify();
            }
        }
    }

    pub(crate) fn stop(&self) {
        // Pair with the check under the lock in caller.
        drop(self.calls.lock().unwrap());
        self.ready.notify_all();
        self.outer.notify();
    }
}
