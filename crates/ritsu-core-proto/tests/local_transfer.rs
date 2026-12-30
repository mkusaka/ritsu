//! transfer checks process-wide reactor shutdown, so cannot share local_io.
#![cfg(not(miri))]
extern crate ritsu as present;
extern crate self as ritsu;
pub use present::*;
pub use ritsu_core_proto::LocalExecutor;
#[path = "../../ritsu/tests/transfer.rs"]
mod transfer_cases;
