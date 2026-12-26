// Never mutate the deque until the complete selection has returned.
macro_rules! steal_steps {
    ($emit:ident) => {
        $emit! {
            fn newest_slot<T, F: FnMut(&T) -> bool>(
                slots: &[Option<T>], head: usize, len: usize, mut eligible: F
            ) -> Option<usize> {
                let mut i = len;
                while i > 0 {
                    i -= 1;
                    let index = physical(head, i, slots.len());
                    if eligible(slots[index].as_ref().unwrap()) {
                        return Some(i);
                    }
                }
                None
            }
        }
    };
}
