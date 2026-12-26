// Move only the shorter side of the gap. For a front-side removal,
// advance the head after shifting the prefix one slot to the right.
macro_rules! prefix_steps {
    ($emit:ident) => {
        $emit! {
            fn erase_prefix<T>(slots: &mut [Option<T>], head: &mut usize, len: &mut usize, selected: usize)
                -> Option<T>
            {
                let (job, mut hole, mut i) = {
                    let start = physical(*head, selected, slots.len());
                    (remove(&mut slots[start]), start, selected)
                };
                while i > 0 {
                    i -= 1;
                    let previous = physical(*head, i, slots.len());
                    let value = remove(&mut slots[previous]).unwrap();
                    place(&mut slots[hole], value);
                    hole = previous;
                }
                *head = physical(*head, 1, slots.len());
                *len -= 1;
                job
            }
        }
    };
}
