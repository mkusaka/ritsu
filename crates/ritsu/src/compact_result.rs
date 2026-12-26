// Shared by pinned storage and the typed result transfer proof.
macro_rules! compact_result {
    ($wrapper:ident) => {
        $wrapper! {
            fn publish<T>(slot: &mut Option<T>, value: T) {
                *slot = Some(value);
            }
            fn extract<T>(slot: &mut Option<T>, destination: &mut Option<T>) {
                *destination = slot.take();
            }
        }
    };
}
