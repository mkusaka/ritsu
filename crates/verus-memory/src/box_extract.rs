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
