//! The tests of `ritsu` in tests/cases/process.rs, on the new core.
#![cfg(all(unix, not(miri)))]
mod shim;

mod cases {
    use crate::shim as ritsu;
    include!("../../ritsu/tests/cases/process.rs");
}
