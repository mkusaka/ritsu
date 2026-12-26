// A successful CAS preserves the anchor and at least one other owner.
// The slow path serializes with upgrade if this could be the last owner.
macro_rules! anchor_steps {
    ($emit:ident) => {
        $emit! {
            fn shared_release(previous: usize) -> Option<usize> {
                if previous > 2 { Some(previous - 1) } else { None }
            }
        }
    };
}
