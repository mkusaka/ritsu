use super::{budget, Io, Readiness, Side, Ticket, Watch};
use crate::moving_core::task::discard;
use std::{
    io,
    sync::Arc,
    task::{Context, Poll, Waker},
};

#[cfg(all(test, unix, not(ritsu_core_model)))]
#[path = "attempt_tests.rs"]
mod attempt_tests;

/// One registration per direction. Keep one state per task and descriptor.
/// Dropping it cancels both waits without undoing completed I/O.
#[derive(Default)]
pub struct PollState {
    read: Option<Registration>,
    write: Option<Registration>,
}

impl PollState {
    /// No allocations until a poll has to wait.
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

// Unlike Operation, a hand-written poll can outlive the source itself.
struct Registration {
    at: Arc<Readiness>,
    ticket: Option<Ticket>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket.take() {
            self.at.leave(ticket);
        }
    }
}

impl<S: Watch> Io<S> {
    /// Poll a nonblocking read. A pending call replaces this state's read waker.
    pub fn poll_read_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        operation: impl FnMut(&S) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.poll_registered(&mut state.read, cx, Side::Read, operation)
    }

    /// Like `poll_read_with`, independently for writes.
    pub fn poll_write_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        operation: impl FnMut(&S) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.poll_registered(&mut state.write, cx, Side::Write, operation)
    }

    fn poll_registered<R, F: FnMut(&S) -> io::Result<R>>(
        &self,
        registration: &mut Option<Registration>,
        cx: &mut Context<'_>,
        side: Side,
        mut operation: F,
    ) -> Poll<io::Result<R>> {
        // Hand-written polls must try even without a new edge. In particular,
        // the caller can change the operation between two polls.
        let waker = cx.waker();
        let run = |operation: &mut F, source: &S| loop {
            if budget::poll_available(&mut Context::from_waker(waker)).is_pending() {
                return Ok(Poll::Pending);
            }
            budget::spend();
            match operation(source) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(e),
                result => return Ok(Poll::Ready(result)),
            }
        };
        let result = match run(&mut operation, self.get_ref()) {
            Ok(result) => result,
            Err(_) => {
                let mut subscribed = false;
                let wait = |at: &Arc<Readiness>, waker: &Waker| {
                    if registration
                        .as_ref()
                        .is_some_and(|old| !Arc::ptr_eq(&old.at, at))
                    {
                        discard(registration.take());
                    }
                    let current = registration.get_or_insert_with(|| {
                        subscribed = true;
                        Registration {
                            at: at.clone(),
                            ticket: None,
                        }
                    });
                    at.wait(side, &mut current.ticket, waker.clone())
                };
                match self.attempt(waker, side, wait, (&mut operation, run), |_| false) {
                    Poll::Ready(Ok(result)) => result,
                    Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
                    // Data could have arrived between the first try and subscription.
                    Poll::Pending if subscribed => match run(&mut operation, self.get_ref()) {
                        Ok(result) => result,
                        Err(_) => return Poll::Pending,
                    },
                    Poll::Pending => return Poll::Pending,
                }
            }
        };
        if result.is_ready() {
            // A hostile old waker must not destroy a committed result.
            discard(registration.take());
        } else if let Some(old) = registration {
            let _ = old.at.wait(side, &mut old.ticket, cx.waker().clone());
        }
        result
    }
}
