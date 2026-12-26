//! Coalescing broadcast with a private cursor per listener.
use super::DeferredEvent;
use std::sync::{Arc, Mutex};

include!("version_steps.rs");
macro_rules! rust_items { ($($item:item)*) => { $($item)* }; }
version_steps!(rust_items);

#[derive(Default)]
struct State {
    revision: u64,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: DeferredEvent,
}

impl Shared {
    fn close(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        let changed = !state.closed;
        state.closed = true;
        drop(state);
        if changed {
            self.changed.notify_guarded();
        }
        changed
    }
}

// Keep producer ownership separate. Listeners can outlive all writers.
#[derive(Default)]
struct Publishers {
    shared: Arc<Shared>,
}
impl Drop for Publishers {
    fn drop(&mut self) {
        self.shared.close();
    }
}

/// Broadcast monotone revisions without retaining a history of intermediate
/// notifications. Dropping the last publisher closes all listeners.
#[derive(Clone, Default)]
pub struct VersionedEvent(Arc<Publishers>);

impl VersionedEvent {
    /// Create an open event at revision zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Start at the current revision. Prior notifications are already seen.
    pub fn subscribe(&self) -> VersionListener {
        let shared = self.0.shared.clone();
        let seen = shared.state.lock().unwrap().revision;
        VersionListener { shared, seen }
    }

    /// Return the published revision, or None after closure. Revision
    /// u64::MAX is delivered once and closes the event without wrapping.
    pub fn notify(&self) -> Option<u64> {
        let shared = &self.0.shared;
        let mut state = shared.state.lock().unwrap();
        let (next, closed, accepted) = advance(state.revision, state.closed);
        state.revision = next;
        state.closed = closed;
        drop(state);
        if accepted {
            shared.changed.notify_guarded();
            Some(next)
        } else {
            None
        }
    }

    /// Reject further notifications. Return true only on the first close.
    pub fn close(&self) -> bool {
        self.0.shared.close()
    }
}

/// Cloning copies the last observed revision. Both cursors then advance
/// independently. Cloning a listener does not keep the event open.
#[derive(Clone)]
pub struct VersionListener {
    shared: Arc<Shared>,
    seen: u64,
}
impl VersionListener {
    /// The last revision this listener observed.
    pub fn last_seen(&self) -> u64 {
        self.seen
    }

    fn check(shared: &Shared, seen: &mut u64) -> Option<Option<u64>> {
        let state = shared.state.lock().unwrap();
        observe(state.revision, state.closed, seen)
    }

    /// Consume the latest unseen revision, including one queued before
    /// closure, or return None once closed and caught up. Cancelling before
    /// Ready never advances the cursor. Intermediate revisions may coalesce.
    pub async fn changed(&mut self) -> Option<u64> {
        crate::coop::checkpoint().await;
        loop {
            if let Some(result) = Self::check(&self.shared, &mut self.seen) {
                return result;
            }
            let listener = self.shared.changed.listen();
            // Notification before registration is sticky in the revision.
            // Notification after this recheck selects the listener.
            if let Some(result) = Self::check(&self.shared, &mut self.seen) {
                return result;
            }
            listener.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::VersionedEvent;
    #[test]
    fn last_revision_drains_without_wraparound() {
        let event = VersionedEvent::new();
        event.0.shared.state.lock().unwrap().revision = u64::MAX - 1;
        let mut listener = event.subscribe();
        assert_eq!(event.notify(), Some(u64::MAX));
        assert_eq!(event.notify(), None);
        assert!(!event.close());
        let ex = crate::LocalExecutor::new();
        assert_eq!(ex.run_until(listener.changed()), Some(u64::MAX));
        assert_eq!(ex.run_until(listener.changed()), None);
    }
}
