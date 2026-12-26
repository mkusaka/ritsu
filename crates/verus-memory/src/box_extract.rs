// Run the ownership-consuming branch only after a non-null swap.
// Keeping the reconstruction expression lazy matters for duplicate takes.
#[allow(unused_macros)]
macro_rules! box_extract {
    ($ptr:ident, $recover:expr) => {
        if $ptr.addr() == 0 {
            None
        } else {
            Some($recover)
        }
    };
}

// Keep the production assertion separate so both proof backends can
// verify the check on the result of the exact exchange they execute.
#[allow(unused_macros)]
macro_rules! box_install {
    ($swap:expr) => {{
        let previous = $swap;
        (previous, previous.addr() == 0)
    }};
}

// The address moved out must come from the same destructive exchange
// that writes the null sentinel. The SC client supplies an AtomicPtr
// permission. The weak client executes an exclusive PCell replacement
// and separately checks the event against the pointer history.
#[allow(unused_macros)]
macro_rules! box_swap {
    (put $slot:expr, $ptr:expr $(, $backend:ident $grant:expr)?) => {
        box_swap!(@exchange $slot, $ptr $(, $backend $grant)?)
    };
    (take $slot:expr, $t:ty $(, $backend:ident $grant:expr)?) => {
        box_swap!(@exchange $slot, core::ptr::null_mut::<$t>() $(, $backend $grant)?)
    };
    (@exchange $slot:expr, $ptr:expr) => {
        $slot.swap($ptr, EXCHANGE)
    };
    (@exchange $slot:expr, $ptr:expr, sc $grant:expr) => {
        $slot.swap($grant, $ptr)
    };
    (@exchange $slot:expr, $ptr:expr, weak $grant:expr) => {
        $slot.replace($grant, $ptr)
    };
}
