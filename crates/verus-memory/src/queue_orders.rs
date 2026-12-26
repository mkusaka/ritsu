// One table for affinity words, inline ticket words and the iRC11
// substitution. Emitter arguments are initial load, CAS win and CAS loss.
macro_rules! ticket_orderings {
    ($emit:ident) => {
        $emit!(Acquire, AcqRel, Acquire);
    };
}
#[allow(unused_macros)]
macro_rules! rust_ticket_orderings {
    ($load:ident, $win:ident, $loss:ident) => {
        const SNAPSHOT: Ordering = Ordering::$load;
        const COMMIT: Ordering = Ordering::$win;
        const REFRESH: Ordering = Ordering::$loss;
    };
}

// Box cells exchange pointers and arbitrate reuse on a separate mask.
// Reservation load and failed CAS share the same observation ordering.
#[allow(unused_macros)]
macro_rules! box_orderings {
    ($emit:ident) => {
        $emit!(AcqRel, Relaxed, Acquire, Release);
    };
}

// The queue and its executable weak-memory clients share all free-mask
// and FIFO operations. Only the proof clients supply trailing resources.
#[allow(unused_macros)]
macro_rules! queue_atomic {
    (observe $word:expr $(, $arg:expr)*) => {
        $word.load(SNAPSHOT $(, $arg)*)
    };
    (commit $word:expr, $old:expr, $new:expr $(, $arg:expr)*) => {
        $word.compare_exchange($old, $new, COMMIT, REFRESH $(, $arg)*)
    };
    (available $mask:expr $(, $arg:expr)*) => {
        $mask.load(MASK_READ $(, $arg)*)
    };
    (reserve $mask:expr, $old:expr, $new:expr $(, $arg:expr)*) => {
        $mask.compare_exchange($old, $new, RESERVE, MASK_READ $(, $arg)*)
    };
    (release $mask:expr, $bits:expr $(, $arg:expr)*) => {
        $mask.fetch_or($bits, RECLAIM $(, $arg)*)
    };
}
