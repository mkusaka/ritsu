// Keep the RMW operands and memory orderings visible to both builds.
// The single owner registers WAITING before taking the sleeping mutex.
// A timeout races with the final swap, leaving any later signal buffered.
// Coalescing publishers must still participate in the release sequence.
macro_rules! park_atomic {
    ($emit:ident) => {
        $emit! {
            fn claim(word) { consumed(word.fetch_sub(1, Ordering::Acquire)) }
            fn waiting(word) { word.load(Ordering::Acquire) == WAITING }
            fn finish(word) { consumed(word.swap(IDLE, Ordering::Acquire)) }
            fn advertise(word) { must_notify(word.swap(SIGNAL, Ordering::Release)) }
        }
    };
}
