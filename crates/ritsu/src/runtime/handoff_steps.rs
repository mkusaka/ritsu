macro_rules! handoff_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn stage_slot<T>(slot: &mut Option<T>, task: T) {
                assert!(slot.is_none());
                *slot = Some(task);
            }
            fn take_slot<T>(slot: &mut Option<T>) -> T {
                slot.take().unwrap()
            }
        }
    };
}
