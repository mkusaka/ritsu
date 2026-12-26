// No other receiver exists. Drop closes admission and rejects queued
// requests before a synchronous drain can block the current thread.
macro_rules! freeze_steps {
    ($emit:ident) => {
        $emit! {
            fn freeze<Q,F>(inbox:Q,flights:F)->F {
                drop(inbox);
                flights
            }
        }
    };
}
