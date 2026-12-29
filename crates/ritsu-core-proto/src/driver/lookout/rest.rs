//! The handshake between an all-asleep sample and a departing worker.
use super::*;

impl Lookout {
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
