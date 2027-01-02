//! Everything a checker has to control: the module of `ritsu`, and event queues.
#[cfg(all(not(ritsu_core_model), ritsu_model = "shuttle"))]
pub(crate) use crate::sys::native::*;
#[cfg(all(not(ritsu_core_model), not(ritsu_model)))]
pub(crate) use crate::sys::*;
#[cfg(all(not(ritsu_core_model), ritsu_model = "loom"))]
#[path = "../sys/native.rs"]
mod chosen;
#[cfg(ritsu_core_model = "loom")]
#[path = "../sys/loom.rs"]
mod chosen;
#[cfg(ritsu_core_model = "shuttle")]
#[path = "../sys/shuttle.rs"]
mod chosen;
#[cfg(any(ritsu_core_model, ritsu_model = "loom"))]
pub(crate) use chosen::*;
// The readiness proof models guard drop as an exclusive release.
pub(crate) use std::mem::drop as release;

// Only native unit tests can refuse a thread start on the calling thread.
#[cfg(all(test, not(ritsu_core_model)))]
#[path = "sys/thread_tests.rs"]
pub(crate) mod thread;

/// The clock of the simulated world hides the one of the shared module.
#[cfg(ritsu_core_model = "shuttle")]
pub(crate) mod time {
    pub(crate) use ritsu_check::sim::now;
}

#[cfg(all(not(ritsu_core_model), target_os = "linux"))]
#[path = "sys/epoll.rs"]
pub mod events;
#[cfg(all(not(ritsu_core_model), target_os = "macos", not(miri)))]
#[path = "sys/kqueue.rs"]
pub mod events;
// Miri cannot call kqueue. Socket-free tests can use the condition variable queue.
#[cfg(all(
    not(ritsu_core_model),
    not(target_os = "linux"),
    any(not(target_os = "macos"), miri)
))]
#[path = "sys/plain.rs"]
pub mod events;
#[cfg(ritsu_core_model)]
#[path = "sys/model.rs"]
pub mod events;

#[cfg(any(
    all(not(ritsu_core_model), target_os = "linux"),
    ritsu_core_model = "shuttle"
))]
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
#[cfg(not(ritsu_core_model))]
const DAY: std::time::Duration = std::time::Duration::from_secs(86_400);

/// How long a wait may take. A look takes no time.
#[cfg(not(ritsu_core_model))]
fn limit(look: bool, deadline: Option<std::time::Instant>) -> Option<std::time::Duration> {
    if look {
        return Some(std::time::Duration::ZERO);
    }
    deadline.map(|due| due.saturating_duration_since(time::now()).min(DAY))
}

/// The queue of the kernel is private and open, so only a signal or a lack of memory can end a
/// wait early. Whoever waits then looks again at once, so without memory it is busy until the
/// kernel has some.
#[cfg(all(
    not(ritsu_core_model),
    any(target_os = "linux", all(target_os = "macos", any(not(miri), test)))
))]
fn waited<T>(result: rustix::io::Result<T>) {
    use rustix::io::Errno;
    match result {
        Ok(_) | Err(Errno::INTR | Errno::NOMEM) => {}
        Err(error) => panic!("waiting for events failed: {error}"),
    }
}

#[cfg(all(
    test,
    not(ritsu_core_model),
    any(target_os = "linux", target_os = "macos")
))]
mod tests {
    use super::waited;
    use rustix::io::Errno;

    #[test]
    fn a_wait_can_end_early_for_a_signal_or_without_memory() {
        waited(Ok(()));
        waited::<()>(Err(Errno::INTR));
        waited::<()>(Err(Errno::NOMEM));
    }

    #[test]
    #[should_panic(expected = "waiting for events failed")]
    fn a_queue_that_is_gone_is_a_bug() {
        waited::<()>(Err(Errno::BADF));
    }
}
