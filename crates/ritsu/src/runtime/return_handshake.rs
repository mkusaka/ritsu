// Verus supplies view and permission arguments on the iRC11 backend.
// The executable weak-atomic API names the Rust wrapping fetch_add
// operation fetch_add_wrapping.
macro_rules! return_atomic {
    ($state:ident, $($op:tt)*) => {
        return_atomic!([$state], $($op)*)
    };
    ([$state:ident, $($arg:expr),+], pending.fetch_add($value:expr, $order:expr)) => {
        $state.pending.fetch_add_wrapping($value, $order, $($arg),+)
    };
    ([$state:ident $(, $arg:expr)*], $field:ident.load($order:expr)) => {
        $state.$field.load($order $(, $arg)*)
    };
    ([$state:ident $(, $arg:expr)*], $field:ident.$method:ident($value:expr, $order:expr)) => {
        $state.$field.$method($value, $order $(, $arg)*)
    };
}

// Shared control flow for the Rust, Loom and weak-memory clients.
// The publishing producer owns the credit until the pending increment.
macro_rules! publish_return {
    ($op:ident, $state:tt) => {{
        $op!($state, pending.fetch_add(1, Ordering::Release));
        $op!($state, parked_full.swap(false, Ordering::AcqRel))
    }};
}

// Only the serial consumer removes pending credits.
macro_rules! drain_returns {
    ($op:ident, $state:tt, $live:expr) => {{
        if $op!($state, pending.load(Ordering::Acquire)) != 0 {
            let count = $op!($state, pending.swap(0, Ordering::Acquire));
            apply_returns($live, count);
        }
    }};
}

// If publish swaps first, the gate acquires its pending increment.
// If it swaps later, it must notify or we already found capacity.
macro_rules! scan_returns {
    ($op:ident, $state:tt, $live:expr, $cap:expr, $drain:expr) => {{
        // A return already visible needs no gate exchange. A stale zero
        // still takes the arm-then-recheck path below.
        if *$live >= $cap {
            $drain;
        }
        if *$live < $cap {
            true
        } else {
            $op!($state, parked_full.swap(true, Ordering::AcqRel));
            $drain;
            if *$live < $cap {
                // Preserve a single RMW chain through the reset. An older
                // publisher may still be finishing its exchange.
                $op!($state, parked_full.swap(false, Ordering::Release));
                true
            } else {
                false
            }
        }
    }};
}
