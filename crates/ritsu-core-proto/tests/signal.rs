//! The tests of `ritsu` in tests/cases/signal.rs, on the new core.
#![cfg(all(unix, not(miri)))]
mod shim;

mod cases {
    use crate::shim as ritsu;
    include!("../../ritsu/tests/cases/signal.rs");
}
