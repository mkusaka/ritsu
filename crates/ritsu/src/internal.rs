//! Parts of Ritsu for its own tests and measurements.
//!
//! **Unstable.** Names and behavior can change in any version. The feature `internals`
//! opens this module and is off by default. If your program needs something from here,
//! please open an issue.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use crate::io::driver::shutdown_idle_reactor;
pub use crate::{
    io::time::shutdown_idle_timer,
    primitives::{
        registration::{AtomicWaker, WaitQueue},
        signals::{Parker, Unparker},
    },
    sim::completion::{Completion, Driver, Id},
    stream::simulated::from_sim_interval,
};

/// What `JoinSet` is made of, for any kind of handle.
pub mod children {
    pub use crate::runtime::children::{Completion, Member, ReadySet};
    pub use verus_memory::Key;
}

/// What `SupervisorHandle::add_spawned` does with the handle of a task.
pub mod spawned {
    pub use crate::supervisor::spawned::{watch, Abortable};
}

/// The error of a task that panicked with this payload.
pub fn panicked(payload: Box<dyn std::any::Any + Send>) -> crate::JoinError {
    crate::JoinError::panic(payload)
}

/// An experiment with a queue of seven places. [`crate::channel::mpsc`] is the one to
/// use.
pub mod mailbox {
    pub use crate::mailbox::{
        channel, Receiver, RecvError, SendError, Sender, TryRecvError, TrySendError, CAPACITY,
    };
}
