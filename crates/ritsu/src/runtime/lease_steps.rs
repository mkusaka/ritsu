// Success acquires the preceding release of this exact admission bit.
// Misses only refresh the candidate mask.
macro_rules! lease_orders {
    ($emit:ident) => {
        $emit!(Relaxed, Acquire, Relaxed, Release);
    };
}
