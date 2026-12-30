#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use crate::core::source::PollState;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub use fallback::PollState;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) use fallback::Waiters;
use std::{
    io,
    task::{ready, Context, Poll},
};
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod fallback {
    //! Registrations owned by callers that poll a descriptor by hand.
    use crate::primitives::{Event, Listener};
    use std::{
        io,
        sync::Mutex,
        task::{Context, Poll},
    };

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
        pub(in crate::io) read: Option<Listener>,
        // A retained ticket alone need not have passed the post-subscribe retry.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        pub(in crate::io) stream_blocked: bool,
        pub(in crate::io) write: Option<Listener>,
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
    pub(in crate::io) struct Waiters(Mutex<Option<Event>>);

    impl Waiters {
        pub(in crate::io) fn subscribe(&self) -> Listener {
            self.0
                .lock()
                .unwrap()
                .get_or_insert_with(Event::new)
                .listen()
        }

        pub(in crate::io) fn notify_guarded(&self) {
            let event = self.0.lock().unwrap().clone();
            if let Some(event) = event {
                event.notify_guarded();
            }
        }
    }
}
/// Reads for hand-written futures and adapters. Implemented by the socket
/// streams and their halves. Pending keeps the wait in the given state and
/// consumes no data. Dropping the state cancels the wait.
pub trait PollRead: Send {
    /// Read a prefix. Zero on a nonempty buffer means EOF.
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>>;
}

/// Poll a prefix as with [`super::read_some`]. Interrupted calls spend the poll
/// budget, or wake and return Pending if no budget is in effect.
pub fn poll_read_some<R: PollRead + ?Sized>(
    source: &mut R,
    state: &mut PollState,
    cx: &mut Context<'_>,
    dst: &mut [u8],
) -> Poll<io::Result<usize>> {
    loop {
        match ready!(source.poll_read(state, cx, dst)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                ready!(crate::coop::poll_retry_interrupted(cx));
            }
            Ok(n) if n > dst.len() => return Poll::Ready(Err(io::ErrorKind::InvalidData.into())),
            result => return Poll::Ready(result),
        }
    }
}

/// Writes for hand-written futures and adapters. Pending has written nothing
/// and keeps the wait in the given state.
pub trait PollWrite: Send {
    /// Write a possibly partial prefix.
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>>;

    /// Write a possibly partial prefix of the concatenated slices.
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>>;

    /// Poll form of [AsyncWrite::flush](super::AsyncWrite::flush). The
    /// default suits writers without a userspace buffer.
    fn poll_flush(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    /// Poll form of [AsyncWrite::close_write](super::AsyncWrite::close_write).
    /// Sockets finish immediately. An already disconnected socket counts as
    /// success.
    fn poll_close_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>>;
}
