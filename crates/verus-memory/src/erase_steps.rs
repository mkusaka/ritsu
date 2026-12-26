// The verifier attaches the gap invariant to this exact shift loop.
macro_rules! erase_steps {
    ($emit:ident) => {
        $emit! {
            fn erase_slot<T>(slots: &mut [Option<T>], head: usize, len: &mut usize, selected: usize)
                -> Option<T>
            {
                let (job, mut hole, mut i) = {
                    let start = physical(head, selected, slots.len());
                    (remove(&mut slots[start]), start, selected + 1)
                };
                while i < *len {
                    let next = physical(head, i, slots.len());
                    let value = remove(&mut slots[next]).unwrap();
                    place(&mut slots[hole], value);
                    hole = next;
                    i += 1;
                }
                *len -= 1;
                job
            }
        }
    };
}
