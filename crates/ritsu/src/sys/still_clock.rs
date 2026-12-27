//! Loom has no clock and the released Shuttle has none either. Time that stands
//! still shows code that relies on a deadline to make progress.
pub(crate) use std::time::Instant;

pub(crate) fn now() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}
