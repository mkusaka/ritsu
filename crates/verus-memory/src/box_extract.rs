// Run the ownership-consuming branch only after a non-null swap.
// Keeping the reconstruction expression lazy matters for duplicate takes.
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
macro_rules! box_install {
    ($swap:expr) => {{
        let previous = $swap;
        (previous, previous.addr() == 0)
    }};
}
