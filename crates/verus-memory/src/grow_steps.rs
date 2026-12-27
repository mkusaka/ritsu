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

// The old ring is intact if capacity arithmetic fails.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_none() == (n > usize::MAX / 2),
        out.is_some() ==> out.unwrap() > n && out.unwrap() == if n < 2 { 4 } else { 2 * n },
))]
fn capacity_for(n: usize) -> Option<usize> {
    if n > usize::MAX / 2 {
        None
    } else if n < 2 {
        Some(4usize)
    } else {
        Some(n * 2)
    }
}

// Only a rejected value can enter the allocation path.
macro_rules! append_or_grow {
    ($offer:expr, $item:ident, $len:expr, $cap:ident, $overflow:expr, $grow:expr $(,)?) => {
        if let Err($item) = $offer {
            let $cap = match capacity_for($len) {
                Some(next) => next,
                None => $overflow,
            };
            $grow
        }
    };
}
