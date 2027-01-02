//! The poll forms, for hyper and other callers that keep no future.
//!
//! Records are sent by the operation in the stream, so only reads of the inner
//! stream use the wait state of the caller.
use super::*;
use ritsu::{
    coop::checkpoint,
    io::{PollRead, PollState, PollWrite},
};

/// A checkpoint keeps no progress of its own, so each poll may use a new one.
fn poll_checkpoint(cx: &mut Context<'_>) -> Poll<()> {
    pin!(checkpoint()).poll(cx)
}

/// As [`TlsStream::read`], but one call can read several ready records until
/// `dst` is full or the cooperative budget runs out. Pending has consumed no
/// plaintext, and wakes the task for progress of pending records as well.
impl<S: Transport> PollRead for TlsReadHalf<S>
where
    S::Reader: PollRead,
{
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let (result, deferred) = steps::read(&mut (&mut *self, state, cx), dst);
        if let Some(error) = deferred {
            self.deferred = Some(error);
        }
        result
    }

    fn relax_read_buffer(&mut self) {
        self.receiver.relax();
    }
}

impl<S: Transport> steps::Source<io::Error>
    for (&mut TlsReadHalf<S>, &mut PollState, &mut Context<'_>)
where
    S::Reader: PollRead,
{
    fn checkpoint_and_push(&mut self) -> bool {
        if self.0.meter.rest() {
            self.2.waker().wake_by_ref();
            return false;
        }
        if poll_checkpoint(self.2).is_pending() {
            return false;
        }
        // Also makes a best effort to send the alert for a failure.
        self.0.shared.push(self.2, Side::Read);
        true
    }

    fn take(&mut self, dst: &mut [u8]) -> Option<io::Result<usize>> {
        self.0.shared.session.lock().unwrap().take(dst)
    }

    fn deferred(&mut self) -> Option<io::Error> {
        self.0.deferred.take()
    }

    fn process(&mut self) -> Poll<io::Result<()>> {
        let (read, state, cx) = self;
        let TlsReadHalf {
            receiver, shared, ..
        } = &mut **read;
        ready!(shared.poll_input(cx, |cx| receiver.poll_fill(state, cx)))?;
        read.feed();
        Poll::Ready(Ok(()))
    }
}

/// As the methods of [`TlsStream`] with these names. A pending write has
/// accepted nothing. A blocked write does not hold the read half.
impl<S: Transport> PollWrite for TlsWriteHalf<S> {
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_write_vectored(state, cx, &[io::IoSlice::new(src)])
    }
    fn poll_write_vectored(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        if src.iter().all(|part| part.is_empty()) {
            return Poll::Ready(Ok(0));
        }
        ready!(poll_checkpoint(cx));
        Shared::poll_parts(&self.complete, cx, src)
    }
    fn poll_flush(&mut self, _: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.complete.shared().poll_flush(cx, Side::Write)
    }
    fn poll_close_write(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.complete.shared().poll_close(cx)
    }
}

impl<S: Transport> PollRead for TlsStream<S>
where
    S::Reader: PollRead,
{
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.read.poll_read(state, cx, dst)
    }

    fn relax_read_buffer(&mut self) {
        self.read.relax_read_buffer();
    }
}

impl<S: Transport> PollWrite for TlsStream<S> {
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.write.poll_write(state, cx, src)
    }
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.write.poll_write_vectored(state, cx, src)
    }
    fn poll_flush(&mut self, state: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.write.poll_flush(state, cx)
    }
    fn poll_close_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.write.poll_close_write(state, cx)
    }
}
