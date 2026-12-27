// Rust and Loom take the same transitions as the weak-memory client.
// Only the verifier supplies the view and atomic permissions.
macro_rules! token_park {
    ($cell:expr $(, $proof:expr)*) => {
        $cell.compare_exchange(EMPTY, PARKED, Ordering::AcqRel, Ordering::Acquire $(, $proof)*)
    };
}

macro_rules! token_swap {
    ($cell:expr, $next:expr $(, $proof:expr)*) => {
        $cell.swap($next, Ordering::AcqRel $(, $proof)*)
    };
}

macro_rules! interrupt_due {
    ($previous:expr) => {
        $previous == PARKED
    };
}
