//! `futures_io` traits in both directions.
use crate::{
    compat::{bounded, offered},
    Compat,
};
use futures_io::{AsyncRead, AsyncWrite};
use ritsu::io::{PollRead, PollWrite};
use std::{
    future::poll_fn,
    io::{self, IoSlice},
    pin::Pin,
    task::{Context, Poll},
};

// futures-io forbids both errors. Ready need not have registered a waker.
fn retry<T>(cx: &Context<'_>, result: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
    match result {
        Poll::Ready(Err(e))
            if matches!(
                e.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) =>
        {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
        other => other,
    }
}

impl<T: PollRead + Unpin> AsyncRead for Compat<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = this.inner.poll_read(&mut this.state, cx, dst);
        retry(cx, bounded(result, || dst.len()))
    }
}

impl<T: PollWrite + Unpin> AsyncWrite for Compat<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = self.get_mut().write_checked(cx, src);
        retry(cx, result)
    }
    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = self.get_mut().write_vectored_checked(cx, src);
        retry(cx, result)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let result = this.inner.poll_flush(&mut this.state, cx);
        retry(cx, result)
    }
    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let result = this.inner.poll_close_write(&mut this.state, cx);
        retry(cx, result)
    }
}

/// Gives any `futures_io` stream Ritsu's AsyncRead and AsyncWrite.
///
/// The inner stream keeps its own requirements. If it needs a particular
/// reactor or runtime, that must be running. Dropping a pending read or write
/// transfers nothing, provided the inner stream follows the `futures_io` rule
/// that a pending poll has transferred nothing. A pending poll may also come from a
/// record of earlier events, and this adapter cannot tell. **An HTTP client of Ritsu
/// therefore never reuses a connection over it**: a second send on a `ClientConnection`
/// fails, and a pool opens a connection for each request. A stream that reads its source
/// in every poll can keep reuse by implementing
/// [ritsu::io::AsyncRead](ritsu::io::AsyncRead#pending) for a type of your own.
/// A Tokio stream behind `futures_io` can be pending without a wake in a Tokio task
/// without budget. Wrap that one in `FromTokio`.
#[derive(Debug)]
pub struct FromFutures<T>(T);

impl<T> FromFutures<T> {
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

impl<T: AsyncRead + Unpin + Send> ritsu::io::AsyncRead for FromFutures<T> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        poll_fn(|cx| {
            let result = bounded(Pin::new(&mut self.0).poll_read(cx, dst), || dst.len());
            // Nothing says that this stream has looked, so in a look its pending poll
            // counts as interrupted.
            if result.is_pending() && ritsu::coop::looks() {
                cx.waker().wake_by_ref();
            }
            result
        })
        .await
    }
}

impl<T: AsyncWrite + Unpin + Send> ritsu::io::AsyncWrite for FromFutures<T> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        poll_fn(|cx| bounded(Pin::new(&mut self.0).poll_write(cx, src), || src.len())).await
    }
    // The trait cannot say whether the stream takes several buffers, so
    // is_write_vectored stays false.
    async fn write_vectored<'a>(&'a mut self, parts: &'a [IoSlice<'a>]) -> io::Result<usize> {
        poll_fn(|cx| {
            bounded(Pin::new(&mut self.0).poll_write_vectored(cx, parts), || {
                offered(parts)
            })
        })
        .await
    }
    async fn flush(&mut self) -> io::Result<()> {
        poll_fn(|cx| Pin::new(&mut self.0).poll_flush(cx)).await
    }
    /// Calls `poll_close`. Some streams also stop reading when closed.
    async fn close_write(&mut self) -> io::Result<()> {
        poll_fn(|cx| Pin::new(&mut self.0).poll_close(cx)).await
    }
}
