// All generation and free-list changes go through these operations.
macro_rules! arena_steps {
    ($emit:ident) => {
        $emit! {
            struct Cell<T> {
                generation: u64,
                value: Option<T>,
                next: Option<usize>,
            }
            fn allocate_cell<T>(slots: &mut Vec<Cell<T>>, free: &mut Option<usize>, value: T)
                -> (usize, u64)
            {
                match *free {
                    Some(index) => {
                        let slot = &mut slots[index];
                        *free = slot.next.take();
                        place(&mut slot.value, value);
                        (index, slot.generation)
                    }
                    None => {
                        let index = slots.len();
                        slots.push(Cell { generation: 0, value: Some(value), next: None });
                        (index, 0)
                    }
                }
            }
            fn retire_cell<T>(cell: &mut Cell<T>, index: usize, free: &mut Option<usize>)
                -> Option<T>
            {
                let old = remove(&mut cell.value);
                if let Some(next) = advance(cell.generation) {
                    cell.generation = next;
                    cell.next = *free;
                    *free = Some(index);
                }
                old
            }
        }
    };
}
