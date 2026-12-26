// Shared with the iRC11 client. Retention borrows an existing owner.
// Physical release acquires preceding owners' views before destruction.
macro_rules! strong_orders {
    ($emit:ident) => {
        $emit!(Relaxed, AcqRel, Relaxed, Acquire);
    };
}
