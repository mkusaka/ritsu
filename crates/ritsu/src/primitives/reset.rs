//! Level-triggered broadcast and single-credit auto-reset notifications.
use super::{enter, listening, poll_listener, raise, reset_flag, wake_batch, Tickets};
use crate::sys::sync::Mutex;
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

#[derive(Default)]
struct Gate {
    raised: bool,
    waiters: Tickets,
}

/// A gate that stays open until it is reset. Clones share the same gate.
///
/// Opening it releases every registered wait. A later reset affects only
/// future calls to [`ManualResetEvent::wait`] and cannot revoke a release.
#[derive(Clone, Default)]
pub struct ManualResetEvent(Arc<Mutex<Gate>>);

impl ManualResetEvent {
    /// Create a gate that is initially open if `raised` is true.
    pub fn new(raised: bool) -> Self {
        Self(Arc::new(Mutex::new(Gate {
            raised,
            waiters: Tickets::default(),
        })))
    }

    /// Wait for the gate to open. Completes immediately if it is open now.
    /// Registration happens in this call, before the first poll.
    pub fn wait(&self) -> ManualWait {
        let mut state = self.0.lock().unwrap();
        let Gate { raised, waiters } = &mut *state;
        let ticket = enter(&mut waiters.pending, &mut waiters.next, *raised);
        ManualWait {
            gate: self.clone(),
            ticket,
        }
    }

    /// Whether the gate is open.
    pub fn is_set(&self) -> bool {
        self.0.lock().unwrap().raised
    }

    /// Open the gate and release all current waits. Returns true if it was
    /// closed.
    pub fn set(&self) -> bool {
        let batch = {
            let mut state = self.0.lock().unwrap();
            let Gate { raised, waiters } = &mut *state;
            raise(&mut waiters.pending, raised)
        };
        if let Some(batch) = batch {
            wake_batch(batch.into_values().flatten());
            true
        } else {
            false
        }
    }

    /// Close the gate for later waits. Returns true if it was open.
    pub fn reset(&self) -> bool {
        reset_flag(&mut self.0.lock().unwrap().raised)
    }
}

/// The future returned by [`ManualResetEvent::wait`]. Dropping it stops waiting and has
/// no effect on others.
#[must_use]
pub struct ManualWait {
    gate: ManualResetEvent,
    ticket: u128,
}

impl Future for ManualWait {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if !listening(this.ticket) {
            return Poll::Ready(());
        }
        let next = cx.waker().clone();
        let mut state = this.gate.0.lock().unwrap();
        let old = poll_listener(&mut state.waiters.pending, &mut this.ticket, Some(next));
        drop(state);
        if old.is_ok() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

impl Drop for ManualWait {
    fn drop(&mut self) {
        if listening(self.ticket) {
            let old = self.gate.0.lock().unwrap().waiters.remove(self.ticket);
            super::retire_observer(old.flatten());
        }
    }
}
