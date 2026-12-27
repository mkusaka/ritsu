// Wrapping process-wide observations. Never use the return value
// of this increment for scheduling or publication.
macro_rules! poll_event_steps {
    ($emit:ident) => {
        $emit! {
            #[inline]
            pub(crate) fn count_poll_event(counter:&AtomicUsize) {
                counter.fetch_add(1, Relaxed);
            }
        }
    };
}
