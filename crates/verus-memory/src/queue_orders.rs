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
