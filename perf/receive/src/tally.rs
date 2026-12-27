//! Counts what crosses the socket and what reaches hyper. The same wrappers sit
//! at the same two places for both runtimes.
use ritsu::io::{AsyncRead as RitsuRead, AsyncWrite as RitsuWrite, PollRead, PollState, PollWrite};
use std::{
    io::{self, IoSlice},
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Calls at one place, in one direction.
#[derive(Debug, Default)]
pub struct Calls {
    pub done: AtomicU64,
    pub bytes: AtomicU64,
    /// Calls that found nothing and wait for a wake.
    pub pending: AtomicU64,
}
impl Calls {
    const fn new() -> Self {
        Self {
            done: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            pending: AtomicU64::new(0),
        }
    }
    fn note<T>(&self, result: &Poll<io::Result<T>>, bytes: impl FnOnce(&T) -> usize) {
        match result {
            Poll::Ready(Ok(value)) => {
                self.done.fetch_add(1, Relaxed);
                self.bytes.fetch_add(bytes(value) as u64, Relaxed);
            }
            Poll::Ready(Err(_)) => (),
            Poll::Pending => {
                self.pending.fetch_add(1, Relaxed);
            }
        }
    }
    pub fn take(&self) -> [u64; 3] {
        [&self.done, &self.bytes, &self.pending].map(|count| count.swap(0, Relaxed))
    }
}
/// Ciphertext from and to the socket, then plaintext to and from hyper.
pub static RECEIVED: Calls = Calls::new();
pub static SENT: Calls = Calls::new();
pub static DELIVERED: Calls = Calls::new();

pub static ACCEPTED: Calls = Calls::new();

/// Around the socket, or around the TLS stream below the adapter to hyper.
pub struct Counted<T>(T, &'static Calls, &'static Calls);
impl<T> Counted<T> {
    pub fn socket(inner: T) -> Self {
        Self(inner, &RECEIVED, &SENT)
    }
    pub fn plain(inner: T) -> Self {
        Self(inner, &DELIVERED, &ACCEPTED)
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Counted<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = dst.filled().len();
        let result = Pin::new(&mut self.0).poll_read(cx, dst);
        self.1.note(&result, |()| dst.filled().len() - before);
        result
    }
}
impl<T: AsyncWrite + Unpin> AsyncWrite for Counted<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write(cx, src);
        self.2.note(&result, |count| *count);
        result
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write_vectored(cx, src);
        self.2.note(&result, |count| *count);
        result
    }
    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

impl<T: PollRead> PollRead for Counted<T> {
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let result = self.0.poll_read(state, cx, dst);
        self.1.note(&result, |count| *count);
        result
    }
}
// Only the handshake reads through this.
impl<T: RitsuRead> RitsuRead for Counted<T> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.0.read(dst).await
    }
}
impl<T: RitsuWrite> RitsuWrite for Counted<T> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let count = self.0.write(src).await?;
        self.2.note(&Poll::Ready(Ok(count)), |count| *count);
        Ok(count)
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.0.close_write().await
    }
}

impl<T: PollWrite> PollWrite for Counted<T> {
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = self.0.poll_write(state, cx, src);
        self.2.note(&result, |count| *count);
        result
    }
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = self.0.poll_write_vectored(state, cx, src);
        self.2.note(&result, |count| *count);
        result
    }
    fn poll_flush(&mut self, state: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.poll_flush(state, cx)
    }
    fn poll_close_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.0.poll_close_write(state, cx)
    }
}
