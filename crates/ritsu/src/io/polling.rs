//! Registrations owned by callers that poll a descriptor by hand.
use crate::primitives::{Event, Listener};
use std::sync::Mutex;

/// Wait state for `Async::poll_read_with` and `Async::poll_write_with`.
///
/// Keep one value for the lifetime of a reader or writer and pass it to each
/// poll. Reads and writes use separate registrations, so one value can serve
/// both directions of a task. Tasks that poll concurrently need a value each.
/// Every pending value is notified, so tasks cannot steal a wakeup from each
/// other. Polling again with another waker replaces the earlier one.
///
/// A pending value belongs to the descriptor it was polled with. Use a new
/// value for another descriptor. Dropping it cancels the registration and
/// releases the waker, but does not undo any completed operation.
#[derive(Default)]
pub struct PollState {
    pub(super) read: Option<Listener>,
    pub(super) write: Option<Listener>,
}

impl PollState {
    /// Create a state without registrations. This does not allocate.
    pub fn new() -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for PollState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PollState")
            .field("read_pending", &self.read.is_some())
            .field("write_pending", &self.write.is_some())
            .finish()
    }
}

/// Broadcast for one direction, allocated on the first pending poll. The
/// mutex orders every subscription before or after a notification. Checking
/// for the event without it could miss a subscriber that saw no data yet.
#[derive(Default)]
pub(super) struct Waiters(Mutex<Option<Event>>);

impl Waiters {
    pub(super) fn subscribe(&self) -> Listener {
        self.0
            .lock()
            .unwrap()
            .get_or_insert_with(Event::new)
            .listen()
    }

    pub(super) fn notify_guarded(&self) {
        let event = self.0.lock().unwrap().clone();
        if let Some(event) = event {
            event.notify_guarded();
        }
    }
}
