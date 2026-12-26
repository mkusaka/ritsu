macro_rules! lock_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn withdraw<T>(slot: &mut Option<T>) -> Option<T> {
                slot.take()
            }
            fn restore<T>(slot: &mut Option<T>, value: T) {
                *slot = Some(value);
            }
            fn exclusive(references: usize) -> bool { references == 1 }
        }
    }
}
