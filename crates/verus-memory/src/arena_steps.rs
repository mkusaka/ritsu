// All generation and free-list changes go through these operations.
#[cfg_attr(verus_only, verus_verify)]
struct Cell<T> {
    generation: u64,
    value: Option<T>,
    next: Option<usize>,
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires match *old(free) {
        Some(i) => i < old(slots).len() && old(slots)@[i as int].value.is_none(),
        None => old(slots).len() < usize::MAX,
    },
    ensures match *old(free) {
        Some(i) => out == (i, old(slots)@[i as int].generation)
            && *final(free) == old(slots)@[i as int].next
            && final(slots)@ == old(slots)@.update(i as int, Cell {
                generation: out.1, value: Some(value), next: None,
            }),
        None => out == (old(slots).len() as usize, 0u64) && final(free).is_none()
            && final(slots)@ == old(slots)@.push(Cell { generation: 0, value: Some(value), next: None }),
    },
))]
fn allocate_cell<T>(slots: &mut Vec<Cell<T>>, free: &mut Option<usize>, value: T) -> (usize, u64) {
    match *free {
        Some(index) => {
            let slot = &mut slots[index];
            *free = slot.next.take();
            place(&mut slot.value, value);
            (index, slot.generation)
        }
        None => {
            let index = slots.len();
            slots.push(Cell {
                generation: 0,
                value: Some(value),
                next: None,
            });
            (index, 0)
        }
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires old(cell).value.is_some(), old(cell).next.is_none(),
    ensures out == old(cell).value, final(cell).value.is_none(),
        if old(cell).generation == u64::MAX {
            final(cell).generation == u64::MAX && final(cell).next.is_none()
            && *final(free) == *old(free)
        } else {
            final(cell).generation == old(cell).generation + 1
            && final(cell).next == *old(free) && *final(free) == Some(index)
        },
))]
fn retire_cell<T>(cell: &mut Cell<T>, index: usize, free: &mut Option<usize>) -> Option<T> {
    let old = remove(&mut cell.value);
    if let Some(next) = advance(cell.generation) {
        cell.generation = next;
        cell.next = *free;
        *free = Some(index);
    }
    old
}
