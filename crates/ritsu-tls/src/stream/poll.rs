//! The poll forms, for hyper and other callers that keep no future.
//!
//! Records are sent by the operation in the stream, so only reads of the inner
//! stream use the wait state of the caller.
use super::*;
use ritsu::{
    coop::checkpoint,
    io::{PollRead, PollState, PollWrite},
};
use steps::{read_step, ReadStep};

/// A checkpoint keeps no progress of its own, so each poll may use a new one.
fn poll_checkpoint(cx: &mut Context<'_>) -> Poll<()> {
    pin!(checkpoint()).poll(cx)
}

/// As [`TlsStream::read`], but one call goes on while more input is there without
/// a wait, until `dst` is full. Pending has consumed no plaintext, and wakes the
/// task for progress of pending records as well.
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
        if dst.is_empty() {
            return Poll::Ready(Ok(0));
        }
        // Whatever ends this after some plaintext is found again by the next
        // read, except an error of the inner stream.
        let mut count = 0;
        while count < dst.len() {
            let next = match self.poll_more(state, cx, &mut dst[count..]) {
                Poll::Ready(result) => Some(result),
                Poll::Pending => None,
            };
            let (step, deferred) = read_step(count, next);
            if let Some(error) = deferred {
                self.deferred = Some(error);
            }
            match step {
                ReadStep::More(total) => count = total,
                ReadStep::Return(result) => return Poll::Ready(result),
                ReadStep::Wait => return Poll::Pending,
            }
        }
        Poll::Ready(Ok(count))
    }
}

impl<S: Transport> TlsReadHalf<S>
where
    S::Reader: PollRead,
{
    /// The next plaintext, up to one batch of ciphertext.
    fn poll_more(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            ready!(poll_checkpoint(cx));
            // This also makes a best effort to send the alert for a failure.
            self.shared.push(cx, Side::Read);
            if let Some(result) = self.shared.session.lock().unwrap().take(dst) {
                return Poll::Ready(result);
            }
            if let Some(error) = self.deferred.take() {
                return Poll::Ready(Err(error));
            }
            let Self {
                receiver, shared, ..
            } = self;
            ready!(shared.poll_input(cx, |cx| receiver.poll_fill(state, cx)))?;
            self.feed()?;
        }
    }
}

/// As the methods of [`TlsStream`] with these names. A pending write has
/// accepted nothing. A blocked direction never keeps reads from progress.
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
        self.shared.poll_parts(cx, src)
    }
    fn poll_flush(&mut self, _: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.shared.poll_flush(cx, Side::Write)
    }
    fn poll_close_write(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.shared.poll_close(cx)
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
