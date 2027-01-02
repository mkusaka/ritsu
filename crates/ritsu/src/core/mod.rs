//! Shared with the model and test crate, which also exercises the experimental APIs.
#[cfg(test)]
use crate::LocalExecutor;
macro_rules! runtime_lock {
    ($mutex:expr, $class:ident) => {{
        #[cfg(all(feature = "runtime-debug", not(ritsu_core_model)))]
        let guard =
            crate::debug::locks::lock($mutex, crate::debug::locks::Class::$class, false, || {});
        #[cfg(not(all(feature = "runtime-debug", not(ritsu_core_model))))]
        let guard = $mutex.lock().unwrap();
        guard
    }};
}

mod base {
    #[cfg(test)]
    pub use crate::internal::children::{Completion, Key, Member, ReadySet};
    #[cfg(feature = "diagnostics")]
    pub(crate) use crate::internal::Labels;
    pub(crate) use crate::{
        blocking,
        coop::{checkpoint, yield_now},
        internal::{budget, local_executor, panicked, LocalPoller, LocalQueue},
        JoinError as Panic, Task,
    };
    #[cfg(all(test, unix))]
    pub(crate) use crate::{coop::look, time::timeout};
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
mod group;
#[cfg(test)]
mod local;
mod marks;
mod park;
mod place;
mod probe;
pub(crate) mod readiness;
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
