use super::atomic::{AtomicU8, Ordering};

include!("uring_transition.rs");

macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
gate_transition!(rust_items);

// Queued (0) branches into running (1) or cancelled (2), both end at done (3).
pub(super) struct Gate(AtomicU8);

impl Gate {
    pub(super) fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    fn apply(&self, action: Action) -> bool {
        let mut before = self.0.load(Ordering::Acquire);
        while let Some(next) = transition(before, action) {
            match self
                .0
                .compare_exchange(before, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(actual) => before = actual,
            }
        }
        false
    }

    pub(super) fn start(&self) -> bool {
        self.apply(Action::Start)
    }
    pub(super) fn cancel(&self) -> bool {
        self.apply(Action::Cancel)
    }
    pub(super) fn finish(&self) -> bool {
        self.apply(Action::Finish)
    }
}
