//! Existing I/O clients on the prototype owner; the adapters here are still
//! those of ritsu. local_executor exercises prototype registrations directly.
#![cfg(not(miri))]
extern crate ritsu as present;
extern crate self as ritsu;
pub use present::*;
pub use ritsu_core_proto::LocalExecutor;

#[path = "../../ritsu/tests/borrowed.rs"]
mod borrowed_cases;
#[path = "../../ritsu/tests/buffered.rs"]
mod buffered_cases;
#[path = "../../ritsu/tests/byte_stream.rs"]
mod byte_stream_cases;
#[path = "../../ritsu/tests/descriptor.rs"]
mod descriptor_cases;
#[path = "../../ritsu/tests/files.rs"]
mod files_cases;
#[path = "../../ritsu/tests/fs.rs"]
mod fs_cases;
#[path = "../../ritsu/tests/io.rs"]
mod io_cases;
#[path = "../../ritsu/tests/platform.rs"]
mod platform_cases;
#[path = "../../ritsu/tests/read_append.rs"]
mod read_append_cases;
#[path = "../../ritsu/tests/readiness.rs"]
mod readiness_cases;
#[path = "../../ritsu/tests/remote_task.rs"]
mod remote_task_cases;
#[path = "../../ritsu/tests/split.rs"]
mod split_cases;
