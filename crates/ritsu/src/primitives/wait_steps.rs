// Shared by Event, Mutex and permit selection.
macro_rules! wait_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn next_ticket(id: u128) -> Option<u128> {
                if id == u128::MAX { None } else { Some(id + 1) }
            }
            fn forward(removed: bool) -> bool {
                !removed
            }
        }
    };
}
