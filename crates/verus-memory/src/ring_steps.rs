// The head and logical length describe the occupied prefix, including
// zero-capacity rings. The proof root supplies the wrapped offset pos.
#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(len) <= old(slots).len(),
        *old(len) < old(slots).len() ==> head < old(slots).len() &&
            old(slots)@[pos(head as int, *old(len) as int, old(slots).len() as int)].is_none(),
    ensures if *old(len) == old(slots).len() {
        out == Err::<(), T>(item) && *final(len) == *old(len) && final(slots)@ == old(slots)@
    } else {
        out == Ok::<(), T>(()) && *final(len) == *old(len) + 1 &&
        final(slots)@ == old(slots)@.update(
            pos(head as int, *old(len) as int, old(slots).len() as int), Some(item))
    },
))]
fn push_slot<T>(slots: &mut [Option<T>], head: usize, len: &mut usize, item: T) -> Result<(), T> {
    if *len == slots.len() {
        return Err(item);
    }
    let index = physical(head, *len, slots.len());
    place(&mut slots[index], item);
    *len += 1;
    Ok(())
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(len) > 0 ==> *old(head) < old(slots).len(),
    ensures if *old(len) == 0 {
        out.is_none() && *final(len) == 0 && *final(head) == *old(head) &&
            final(slots)@ == old(slots)@
    } else {
        out == old(slots)@[*old(head) as int] && *final(len) + 1 == *old(len) &&
        *final(head) == pos(*old(head) as int, 1, old(slots).len() as int) &&
        final(slots)@ == old(slots)@.update(*old(head) as int, None)
    },
))]
fn pop_slot<T>(slots: &mut [Option<T>], head: &mut usize, len: &mut usize) -> Option<T> {
    if *len == 0 {
        return None;
    }
    let value = remove(&mut slots[*head]);
    *head = physical(*head, 1, slots.len());
    *len -= 1;
    value
}
