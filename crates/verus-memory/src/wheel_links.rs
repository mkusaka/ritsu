// Return only the writes required at surviving neighbors. The removed
// node itself can already have been recycled by the arena.
macro_rules! wheel_links {
    ($emit:ident) => {
        $emit! {
            fn append<K: Copy>(first: &mut Option<K>, last: &mut Option<K>, key: K)
                -> Option<(K, Option<K>)>
            {
                let old_tail = *last;
                *last = Some(key);
                if let Some(tail) = old_tail {
                    Some((tail, Some(key)))
                } else {
                    *first = Some(key);
                    None
                }
            }
            fn detach<K: Copy>(first: &mut Option<K>, last: &mut Option<K>,
                prev: Option<K>, next: Option<K>) -> Patches<K>
            {
                let left = if let Some(k) = prev {
                    Some((k, next))
                } else {
                    *first = next;
                    None
                };
                let right = if let Some(k) = next {
                    Some((k, prev))
                } else {
                    *last = prev;
                    None
                };
                (left, right)
            }
        }
    };
}
