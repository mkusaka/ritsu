//! One waiter. The inbox mutex orders publication against the second check.
use super::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub(super) struct Sleep(AtomicBool);

impl Sleep {
    pub(super) fn arm(&self, ready: impl FnOnce() -> bool) -> bool {
        self.0.store(true, Ordering::SeqCst);
        if ready() {
            self.take();
            return false;
        }
        true
    }

    pub(super) fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}
