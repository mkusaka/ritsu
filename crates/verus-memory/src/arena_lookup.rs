// Included in the native storage module and both proof roots so the
// lookup remains in the same verification scope as Cell.
#[cfg_attr(verus_only, verus_spec(out => ensures
    out == if arena == source && index < slots.len()
        && slots@[index as int].generation == generation
        && slots@[index as int].value.is_some() {
        Some(index)
    } else {
        None
    }
))]
fn locate<T>(
    slots: &[Cell<T>],
    arena: usize,
    source: usize,
    index: usize,
    generation: u64,
) -> Option<usize> {
    if source != arena || index >= slots.len() {
        return None;
    }
    let cell = &slots[index];
    if matches_generation(generation, cell.generation) && cell.value.is_some() {
        Some(index)
    } else {
        None
    }
}
