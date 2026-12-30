//! Mixed local and remote clients. Keep the pool unchanged to isolate the owner.
#![cfg(not(miri))]
extern crate ritsu as present;
extern crate self as ritsu;
pub use present::*;
pub use ritsu_core_proto::LocalExecutor;

#[path = "../../ritsu/tests/blocking.rs"]
mod blocking_cases;
#[path = "../../ritsu/tests/drain.rs"]
mod drain_cases;
#[path = "../../ritsu/tests/e2e.rs"]
mod e2e_cases;
#[path = "../../ritsu/tests/outstanding.rs"]
mod outstanding_cases;
#[path = "../../ritsu/tests/primitives.rs"]
mod primitives_cases;
#[path = "../../ritsu/tests/shield.rs"]
mod shield_cases;
#[path = "../../ritsu/tests/supervisor.rs"]
mod supervisor_cases;
#[path = "../../ritsu/tests/versioned.rs"]
mod versioned_cases;
