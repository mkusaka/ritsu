// Between polls, an embedded task may coexist with an unrelated cached
// signal. It must never select, reset or evict that allocation.
macro_rules! route_storage {
    ($emit:ident) => {
        $emit! {
            fn install_route<T>(cache: &mut Option<T>, incoming: Option<T>) -> bool {
                if let Some(signal) = incoming {
                    *cache = Some(signal);
                    false
                } else {
                    true
                }
            }
            fn selected_route<T>(cache: &Option<T>, embedded: bool) -> Option<&T> {
                if embedded { None } else { cache.as_ref() }
            }
            fn unwind_route<T>(cache: &mut Option<T>, embedded: bool) -> Option<T> {
                if embedded { None } else { cache.take() }
            }
        }
    };
}

// Arc::get_mut supplies exclusive access to both pieces of state.
// The block, owner thread and byte route never change during reuse.
#[allow(unused_macros)]
macro_rules! reset_steps {
    ($emit:ident) => {
        $emit! {
            fn reset_route<T>(gate: &mut T, aborted: &mut bool, idle: T) {
                *gate = idle;
                *aborted = false;
            }
        }
    };
}
