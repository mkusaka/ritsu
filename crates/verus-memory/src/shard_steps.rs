// Explicit affinity is a hint. Bounds are checked independently when
// a key is presented because the source pool may have a different size.
macro_rules! shard_steps {
    ($emit:ident) => {
        $emit! {
            fn lane(hint: usize, count: usize) -> usize {
                hint % count
            }
            fn route(index: usize, count: usize) -> Option<usize> {
                if index < count { Some(index) } else { None }
            }
        }
    };
}
