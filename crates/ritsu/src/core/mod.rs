//! Shared with the model and test crate, which also exercises the experimental APIs.
#[cfg(test)]
use crate::LocalExecutor;
mod base {
    #[cfg(ritsu_model = "loom")]
    pub(crate) use super::native;
    #[cfg(feature = "diagnostics")]
    pub(crate) use crate::internal::Labels;
    #[cfg(not(ritsu_model))]
    pub(crate) use crate::sys as native;
    #[cfg(ritsu_model = "shuttle")]
    pub(crate) use crate::sys::native;
    #[cfg(all(test, unix))]
    pub(crate) use crate::time::timeout;
    pub(crate) use crate::{
        blocking,
        coop::{checkpoint, yield_now},
        internal::{budget, local_executor, panicked, LocalPoller, LocalQueue},
        JoinError as Panic, Task,
    };
    #[cfg(feature = "test-clock")]
    pub use crate::{
        internal::test_clock::{current as current_test_clock, drive, Others},
        time::{AutoAdvanceHold, TestClock, Timer},
    };
}
// The primitive models do not simulate the scheduler; its own model crate does.
mod closing;
mod driver;
mod duty;
pub(crate) mod executor;
#[cfg(test)]
mod local;
mod marks;
#[cfg(ritsu_model = "loom")]
#[path = "../sys/native.rs"]
pub(crate) mod native;
mod park;
mod place;
mod probe;
mod readiness;
mod room;
pub(crate) mod runtime;
mod scope;
mod slab;
pub(crate) mod source;
mod state;
pub(crate) mod sys;
mod supervise {
    pub use crate::time::Monotonic;
}
pub(crate) mod task;
mod term;
mod time;
mod timers;
mod waiters;
