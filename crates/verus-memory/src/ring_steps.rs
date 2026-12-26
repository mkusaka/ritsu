// Production FIFO operations. The verifier checks these bodies over
// arbitrary [Option<T>] states, including zero capacity.
macro_rules! ring_steps {
    ($emit:ident) => {
        $emit! {
            fn push_slot<T>(slots: &mut [Option<T>], head: usize, len: &mut usize, item: T)
                -> Result<(), T>
            {
                if *len == slots.len() {
                    return Err(item);
                }
                let index = physical(head, *len, slots.len());
                place(&mut slots[index], item);
                *len += 1;
                Ok(())
            }
            fn pop_slot<T>(slots: &mut [Option<T>], head: &mut usize, len: &mut usize)
                -> Option<T>
            {
                if *len == 0 {
                    return None;
                }
                let value = remove(&mut slots[*head]);
                *head = physical(*head, 1, slots.len());
                *len -= 1;
                value
            }
        }
    };
}
