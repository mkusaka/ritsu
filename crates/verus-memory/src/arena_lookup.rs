macro_rules! arena_lookup {
    ($emit:ident) => {
        $emit! {
            fn locate<T>(slots: &[Cell<T>], arena: usize, source: usize,
                index: usize, generation: u64) -> Option<usize>
            {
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
        }
    };
}
