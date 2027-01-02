//! All that this crate takes from `ritsu`, and the only place that names it. When this core
//! becomes a module of `ritsu`, these paths change and nothing else.
/// Names in the interface of this crate.
#[cfg(feature = "diagnostics")]
pub(crate) use ritsu::internal::Labels;
#[cfg(all(feature = "runtime-debug", not(ritsu_model), not(verus_only)))]
pub use ritsu::runtime_debug;
#[cfg(all(test, unix, not(ritsu_model)))]
pub(crate) use ritsu::time::timeout;
#[cfg(feature = "test-clock")]
pub use ritsu::time::{AutoAdvanceHold, TestClock};
pub use ritsu::{
    blocking,
    internal::children::{Key, ReadySet},
    supervisor::{
        ChildId, ChildSpec, Failure, Reason, Report, Restart, Supervisor, SupervisorClosed,
        SupervisorHandle,
    },
    sync::CancellationToken,
    JoinError as Panic,
};
pub(crate) use ritsu::{
    coop::{checkpoint, yield_now},
    internal::{
        budget,
        children::{Completion, Member},
        panicked,
        spawned::{watch, Abortable},
    },
    time::Clock,
    Cancelled,
};
#[cfg(all(unix, not(ritsu_model)))]
pub(crate) use ritsu::{
    future::{race, try_join},
    io::{append_from, AsyncRead, AsyncWrite, PollRead, PollState, PollWrite, Transfer},
};
#[cfg(feature = "test-clock")]
pub(crate) use ritsu::{
    internal::test_clock::{current as current_test_clock, drive, Others},
    time::Timer,
};
#[cfg(not(ritsu_model))]
pub(crate) use ritsu::{
    internal::{local_executor, LocalPoller},
    LocalExecutor, Task,
};
