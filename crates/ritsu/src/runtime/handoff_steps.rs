macro_rules! handoff_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn accept_claim<T>(job: Option<T>, closed: bool) -> Result<Option<T>, Option<T>> {
                if closed { Err(job) } else { Ok(job) }
            }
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
