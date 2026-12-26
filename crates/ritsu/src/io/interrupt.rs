// This exact handoff is also compiled with Loom atomics.
use super::{AtomicBool, Ordering};

pub(super) struct Ready(AtomicBool);

impl Ready {
    pub(super) fn initial() -> Self {
        Self(AtomicBool::new(true))
    }

    /// Only the first remote publisher owes an eventfd write.
    pub(super) fn notify(&self, local: bool) -> bool {
        !self.0.swap(true, Ordering::AcqRel) && !local
    }

    pub(super) fn claim(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}
