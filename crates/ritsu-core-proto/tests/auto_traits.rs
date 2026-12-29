//! Keep the guards and channels, but check the local task of this core.
extern crate ritsu as base;
extern crate self as ritsu;
pub use base::{channel, future, sync};
pub use ritsu_core_proto::local::LocalTask as Task;

#[path = "../../ritsu/tests/auto_traits.rs"]
mod cases;
