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
