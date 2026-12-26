// The logical count is distinct from Strong's physical header.
macro_rules! slab_header {
    ($emit:ident) => {
        $emit! {
            Relaxed, Relaxed, AcqRel,
            struct Node<T> {
                count: AtomicUsize,
                value: T,
            }
        }
    };
}
