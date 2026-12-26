// Shared by the owner registry and the executable proof.
macro_rules! compact_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn next_generation(current: u64) -> Option<u64> {
                if current == u64::MAX { None } else { Some(current + 1) }
            }

            fn can_abort(handle: u64, active: Option<u64>) -> bool {
                match active {
                    Some(id) => id == handle,
                    None => false,
                }
            }
        }
    };
}
