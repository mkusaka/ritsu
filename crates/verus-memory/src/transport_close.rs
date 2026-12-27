// Seal reservations after ticket closure. Every closer runs both steps,
// including one racing a suspended first closer. Existing credits can
// still return through a low-bit OR without reopening admission.
macro_rules! close_transport {
    ($close:expr, $bit:ident, $seal:expr) => {{
        let first = $close;
        let $bit = 128u8;
        let _ = $seal;
        first
    }};
}

// The value stays private until its cell can be reused. Evaluate
// removal completely before publishing the free bit.
#[allow(unused_macros)]
macro_rules! release_transport {
    ($take:expr, $release:expr) => {{
        let value = $take;
        let _ = $release;
        value
    }};
}
