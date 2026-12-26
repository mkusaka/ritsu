// A token is unique within one fully drained batch.
macro_rules! ring_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn claim_completion<T>(slot: &mut Option<T>, expected: u64, received: u64) -> Option<T> {
                if expected == received { slot.take() } else { None }
            }
        }
    };
}
