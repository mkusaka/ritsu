// Return only the writes required at surviving neighbors. The removed
// node itself can already have been recycled by the arena.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == write(*old(last), Some(key)), *final(last) == Some(key),
        *final(first) == if old(last).is_none() { Some(key) } else { *old(first) },
))]
fn append<K: Copy>(
    first: &mut Option<K>,
    last: &mut Option<K>,
    key: K,
) -> Option<(K, Option<K>)> {
    let old_tail = *last;
    *last = Some(key);
    if let Some(tail) = old_tail {
        Some((tail, Some(key)))
    } else {
        *first = Some(key);
        None
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (write(prev, next), write(next, prev)),
        *final(first) == if prev.is_none() { next } else { *old(first) },
        *final(last) == if next.is_none() { prev } else { *old(last) },
))]
fn detach<K: Copy>(
    first: &mut Option<K>,
    last: &mut Option<K>,
    prev: Option<K>,
    next: Option<K>,
) -> Patches<K> {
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
