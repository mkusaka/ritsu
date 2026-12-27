//! Everything a checker has to control: the module of `ritsu`, and event queues.
#[cfg(not(ritsu_model))]
#[path = "../../ritsu/src/sys/native.rs"]
mod chosen;
#[cfg(ritsu_model = "loom")]
#[path = "../../ritsu/src/sys/loom.rs"]
mod chosen;
#[cfg(ritsu_model = "shuttle")]
#[path = "../../ritsu/src/sys/shuttle.rs"]
mod chosen;
pub(crate) use chosen::*;

/// The clock of the simulated world hides the one of the shared module.
#[cfg(ritsu_model = "shuttle")]
pub(crate) mod time {
    pub(crate) use ritsu_check::sim::now;
}

#[cfg(all(not(ritsu_model), target_os = "linux"))]
#[path = "sys/epoll.rs"]
pub mod events;
#[cfg(all(not(ritsu_model), target_os = "macos"))]
#[path = "sys/kqueue.rs"]
pub mod events;
#[cfg(ritsu_model)]
#[path = "sys/model.rs"]
pub mod events;

/// An edge of one source.
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub key: u64,
    pub readable: bool,
    pub writable: bool,
    /// The stream had ended when the event was taken from the kernel.
    pub closed: bool,
    /// Urgent data arrived. It can cut a read short.
    pub urgent: bool,
}
