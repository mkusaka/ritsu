// The shared storage proof still checks that distinct offsets never alias.
#[allow(dead_code)]
#[cfg_attr(verus_only, verus_spec(out =>
    requires head < capacity, offset <= capacity,
    ensures out < capacity, out as int == if head + offset < capacity {
        head as int + offset
    } else {
        head as int + offset - capacity
    },
))]
pub(crate) fn physical(head: usize, offset: usize, capacity: usize) -> usize {
    let tail = capacity - head;
    if offset < tail {
        head + offset
    } else {
        offset - tail
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires old(slot).is_none(),
    ensures *final(slot) == Some(value),
))]
pub(crate) fn place<T>(slot: &mut Option<T>, value: T) {
    *slot = Some(value);
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(slot), final(slot).is_none()))]
pub(crate) fn remove<T>(slot: &mut Option<T>) -> Option<T> {
    slot.take()
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() <==> generation < u64::MAX,
        out.is_some() ==> out.unwrap() == generation + 1,
))]
pub(crate) fn advance(generation: u64) -> Option<u64> {
    if generation == u64::MAX {
        None
    } else {
        Some(generation + 1)
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out <==> expected == actual))]
pub(crate) fn matches_generation(expected: u64, actual: u64) -> bool {
    expected == actual
}
