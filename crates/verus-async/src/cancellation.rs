/// A one-way flag and a serialized waiter collection. The publishing
/// expression must atomically set the flag and return its previous state.
/// The first publisher takes the current observers. The subscriber must
/// perform both the flag recheck and registration under the collection
/// lock. Each branch returns any displaced observer to the caller for
/// destruction after unlocking.
#[macro_export]
macro_rules! sticky_broadcast {
    (publish $previous:expr, $detach:expr) => {{
        if $previous {
            None
        } else {
            Some($detach)
        }
    }};
    (listen $cancelled:expr, $unused:expr, $register:expr) => {{
        if $cancelled {
            (true, Some($unused))
        } else {
            $register
        }
    }};
}
