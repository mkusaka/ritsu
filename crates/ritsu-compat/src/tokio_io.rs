//! `tokio::io` traits in both directions. No Tokio runtime is needed.
use crate::{
    compat::{bounded, offered},
    Compat,
};
use ritsu::io::{PollRead, PollWrite};
use std::{
    future::{poll_fn, Future},
    io::{self, IoSlice},
    pin::Pin,
    task::{ready, Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

// Without budget a Tokio stream is pending before it looks, and Tokio wakes the
// task only after the poll. Ritsu takes a pending poll without a wake for a stream
// that has nothing, so wake here as well.
fn polled<T>(mut poll: impl FnMut(&mut Context<'_>) -> Poll<T>) -> impl Future<Output = T> {
    poll_fn(move |cx| {
        let result = poll(cx);
        if result.is_pending() && !tokio::task::coop::has_budget_remaining() {
            cx.waker().wake_by_ref();
        }
        result
    })
}

impl<T: PollRead + Unpin> AsyncRead for Compat<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        // ReadBuf remembers what it has initialized across calls.
        let free = dst.initialize_unfilled();
        let n = ready!(this.inner.poll_read(&mut this.state, cx, free))?;
        if n > free.len() {
            return Poll::Ready(Err(io::ErrorKind::InvalidData.into()));
        }
        dst.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl<T: PollWrite + Unpin> AsyncWrite for Compat<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        bounded(this.inner.poll_write(&mut this.state, cx, src), || {
            src.len()
        })
    }
    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        bounded(
            this.inner.poll_write_vectored(&mut this.state, cx, src),
            || offered(src),
        )
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.inner.poll_flush(&mut this.state, cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.inner.poll_close_write(&mut this.state, cx)
    }
}

/// Gives any `tokio::io` stream Ritsu's AsyncRead and AsyncWrite.
///
/// The inner stream keeps its runtime requirements. Tokio sockets need a
/// Tokio reactor; `tokio::io::duplex` does not. Dropping a pending read or write transfers
/// nothing, provided the inner stream follows Tokio's rule that a pending poll
/// has transferred nothing.
#[derive(Debug)]
pub struct FromTokio<T>(T);

impl<T> FromTokio<T> {
    /// Wrap a stream.
    pub fn new(inner: T) -> Self {
        Self(inner)
    }
    /// Borrow the stream.
    pub fn get_ref(&self) -> &T {
        &self.0
    }
    /// Borrow the stream mutably.
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.0
    }
    /// Return the stream.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T: AsyncRead + Unpin + Send> ritsu::io::AsyncRead for FromTokio<T> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let mut dst = ReadBuf::new(dst);
        polled(|cx| Pin::new(&mut self.0).poll_read(cx, &mut dst)).await?;
        Ok(dst.filled().len())
    }
}

impl<T: AsyncWrite + Unpin + Send> ritsu::io::AsyncWrite for FromTokio<T> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        polled(|cx| bounded(Pin::new(&mut self.0).poll_write(cx, src), || src.len())).await
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [IoSlice<'a>]) -> io::Result<usize> {
        polled(|cx| {
            bounded(Pin::new(&mut self.0).poll_write_vectored(cx, parts), || {
                offered(parts)
            })
        })
        .await
    }
    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }
    async fn flush(&mut self) -> io::Result<()> {
        polled(|cx| Pin::new(&mut self.0).poll_flush(cx)).await
    }
    /// Calls `poll_shutdown`.
    async fn close_write(&mut self) -> io::Result<()> {
        polled(|cx| Pin::new(&mut self.0).poll_shutdown(cx)).await
    }
}
