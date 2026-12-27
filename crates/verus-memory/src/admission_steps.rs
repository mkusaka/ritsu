// Shared by owner pop, thief removal and the Verus index proof.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        remaining == 0 ==> out == usize::MAX,
        remaining > 0 && newest == removed ==> out == older,
        remaining > 0 && newest != removed ==> out == newest,
))]
fn after_removal(remaining: usize, newest: usize, removed: usize, older: usize) -> usize {
    if remaining == 0 {
        usize::MAX
    } else if removed == newest {
        older
    } else {
        newest
    }
}
