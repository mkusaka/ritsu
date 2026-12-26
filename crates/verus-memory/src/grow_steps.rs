// A failed push leaves a full source ring. Transfer its wrapped order
// directly into an empty contiguous destination, then append the new job.
macro_rules! grow_steps {
    ($emit:ident) => {
        $emit! {
            fn grow_and_push<T>(source: &mut [Option<T>], head: usize, destination: &mut [Option<T>], last: T)
                -> usize
            {
                let mut i = 0usize;
                while i < source.len() {
                    let from = physical(head, i, source.len());
                    let value = remove(&mut source[from]).unwrap();
                    place(&mut destination[i], value);
                    i += 1;
                }
                place(&mut destination[i], last);
                i + 1
            }
        }
    };
}
