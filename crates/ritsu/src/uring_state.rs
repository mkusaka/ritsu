use super::atomic::{AtomicU8, Ordering};

include!("uring_transition.rs");

macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
gate_transition!(rust_items);
gate_retry!(rust_items);
macro_rules! orderings {
    ($load:ident,$success:ident,$failure:ident) => {
        const LOAD: Ordering = Ordering::$load;
        const SUCCESS: Ordering = Ordering::$success;
        const FAILURE: Ordering = Ordering::$failure;
    };
}
gate_orders!(orderings);

// Queued (0) branches into running (1) or cancelled (2), both finish (3).
// Losing the request owner before finish closes any nonterminal phase (4).
pub(super) struct Gate {
    state: AtomicU8,
}

impl Gate {
    pub(super) fn new() -> Self {
        Self {
            state: AtomicU8::new(0),
        }
    }

    gate_loop!(rust_items);

    pub(super) fn start(&self) -> bool {
        self.apply(Action::Start)
    }
    pub(super) fn cancel(&self) -> bool {
        self.apply(Action::Cancel)
    }
    pub(super) fn lose(&self) -> bool {
        self.apply(Action::Lose)
    }
    pub(super) fn finish(&self) -> bool {
        self.apply(Action::Finish)
    }
}
