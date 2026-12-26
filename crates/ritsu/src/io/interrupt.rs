// The same swap and signal decision run with Rust, Loom and iRC11.
macro_rules! interrupt_swap {
    ($cell:expr, $pending:expr $(, $proof:expr)*) => {
        $cell.swap($pending, Ordering::AcqRel $(, $proof)*)
    };
}

macro_rules! needs_signal {
    ($previous:expr, $local:expr) => {
        !$previous && !$local
    };
}

#[cfg(test)]
use super::{AtomicBool, Ordering};

#[cfg(test)]
pub(super) struct Ready(AtomicBool);

#[cfg(test)]
impl Ready {
    pub(super) fn initial() -> Self {
        Self(AtomicBool::new(true))
    }

    /// Only the first remote publisher owes an eventfd write.
    pub(super) fn notify(&self, local: bool) -> bool {
        needs_signal!(interrupt_swap!(self.0, true), local)
    }

    pub(super) fn claim(&self) -> bool {
        interrupt_swap!(self.0, false)
    }
}
