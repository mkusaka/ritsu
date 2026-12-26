// The header and payload share the same allocation. The verifier uses
// a permissioned atomic in the same field position.
macro_rules! strong_layout {
    ($emit:ident) => {
        $emit! {
            struct Allocation<T> {
                owners: AtomicUsize,
                value: T,
            }
        }
    };
}
