// The caller holds the anchor lock and has already returned its active
// credit. The remaining credit at count one is the anchor itself.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures if remaining == 1 {
        out == *old(slot) && final(slot).is_none()
    } else {
        out.is_none() && *final(slot) == *old(slot)
    },
))]
fn detach_last<T>(slot: &mut Option<T>, remaining: usize) -> Option<T> {
    if remaining == 1 {
        slot.take()
    } else {
        None
    }
}

// The payload's saved share must be inside the protected option
// before any new anchor can become observable.
#[allow(unused_macros)]
macro_rules! anchor_start {
    ($saved:expr, $entry:ident, $protect:expr, $cell:ident, $allocate:expr $(,)?) => {{
        let $entry = Some($saved);
        let $cell = $protect;
        $allocate
    }};
}
