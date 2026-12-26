// Instantiate the same generic ownership transfers in Rust and Verus.
macro_rules! storage_steps {
    ($emit:ident) => {
        $emit! {
            pub(super) fn physical(head: usize, offset: usize, capacity: usize) -> usize {
                let tail = capacity - head;
                if offset < tail { head + offset } else { offset - tail }
            }
            pub(super) fn place<T>(slot: &mut Option<T>, value: T) {
                *slot = Some(value);
            }
            pub(super) fn remove<T>(slot: &mut Option<T>) -> Option<T> {
                slot.take()
            }
            pub(super) fn advance(generation: u64) -> Option<u64> {
                if generation == u64::MAX { None } else { Some(generation + 1) }
            }
            pub(super) fn matches_generation(expected: u64, actual: u64) -> bool {
                expected == actual
            }
        }
    };
}
