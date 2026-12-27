// Never mutate the deque until the complete selection has returned.
macro_rules! steal_steps {
    ($emit:ident) => {
        $emit! {
            fn newest_slot<T, F: FnMut(&T) -> bool>(
                slots: &[Option<T>], head: usize, len: usize, mut eligible: F
            ) -> Option<usize> {
                let mut i = len;
                let split = slots.len() - head;
                while i > split {
                    i -= 1;
                    if eligible(slots[i - split].as_ref().unwrap()) {
                        return Some(i);
                    }
                }
                while i > 0 {
                    i -= 1;
                    if eligible(slots[head + i].as_ref().unwrap()) {
                        return Some(i);
                    }
                }
                None
            }
        }
    };
}

// Move the shorter surviving side of the gap. Dispatch the head
// directly so a FIFO pop pays no shift cost.
macro_rules! remove_selected {
    ($index:expr, $len:expr, $pop:expr, $prefix:expr, $suffix:expr $(,)?) => {
        if $index == 0 {
            $pop
        } else if $index < $len / 2 {
            $prefix
        } else {
            $suffix
        }
    };
}
