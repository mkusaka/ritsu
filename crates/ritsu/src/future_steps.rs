// The result of the future at this place of the input, if it has none yet.
#[cfg_attr(verus_only, verus_spec(ok =>
    ensures ok == old(slot).is_none(),
        *final(slot) == (if ok { Some(value) } else { *old(slot) }),
))]
fn store_result<T>(slot: &mut Option<T>, value: T) -> bool {
    if slot.is_some() {
        return false;
    }
    *slot = Some(value);
    true
}
