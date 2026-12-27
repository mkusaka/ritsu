// Only a positive count may be retained. The last successful debit
// transfers the physical removal right together with its actual key.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() <==> 0 < count < usize::MAX,
        out.is_some() ==> out.unwrap() == count + 1,
))]
pub(crate) fn increment(count: usize) -> Option<usize> {
    if count == 0 || count == usize::MAX {
        None
    } else {
        Some(count + 1)
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() <==> count > 0,
        out.is_some() ==> out.unwrap() + 1 == count,
))]
pub(crate) fn decrement(count: usize) -> Option<usize> {
    if count == 0 {
        None
    } else {
        Some(count - 1)
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == if previous == 1 { Some(key) } else { None },
))]
pub(crate) fn release_right<T>(previous: usize, key: T) -> Option<T> {
    if previous == 1 {
        Some(key)
    } else {
        None
    }
}
