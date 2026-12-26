// The caller holds the anchor lock and has already returned its active
// credit. The remaining credit at count one is the anchor itself.
macro_rules! weak_steps {
    ($emit:ident) => {
        $emit! {
            fn detach_last<T>(slot: &mut Option<T>, remaining: usize) -> Option<T> {
                if remaining == 1 {
                    slot.take()
                } else {
                    None
                }
            }
        }
    };
}
