// Shared by the FIFO and the executable conservation proof.
macro_rules! permit_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn release_credit(free: usize, has_waiter: bool) -> (usize, bool) {
                if has_waiter { (free, true) } else { (free + 1, false) }
            }
        }
    };
}
