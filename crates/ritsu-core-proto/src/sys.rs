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
#[cfg(all(not(ritsu_model), not(any(target_os = "linux", target_os = "macos"))))]
#[path = "sys/plain.rs"]
pub mod events;
#[cfg(ritsu_model)]
#[path = "sys/model.rs"]
pub mod events;

#[cfg(any(all(not(ritsu_model), target_os = "linux"), ritsu_model = "shuttle"))]
#[path = "sys/alarm.rs"]
mod alarm;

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

/// Some kernels refuse very long waits. An early return is always allowed.
#[cfg(not(ritsu_model))]
const DAY: std::time::Duration = std::time::Duration::from_secs(86_400);

/// How long a wait may take. A look takes no time.
#[cfg(not(ritsu_model))]
fn limit(look: bool, deadline: Option<std::time::Instant>) -> Option<std::time::Duration> {
    if look {
        return Some(std::time::Duration::ZERO);
    }
    deadline.map(|due| due.saturating_duration_since(time::now()).min(DAY))
}

/// The queue of the kernel is private and open, so only a signal can end a wait early.
#[cfg(all(not(ritsu_model), any(target_os = "linux", target_os = "macos")))]
fn waited<T>(result: rustix::io::Result<T>) {
    match result {
        Ok(_) | Err(rustix::io::Errno::INTR) => {}
        Err(error) => panic!("waiting for events failed: {error}"),
    }
}
