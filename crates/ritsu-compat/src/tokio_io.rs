//! `tokio::io` traits in both directions. No Tokio runtime is involved.
use crate::Compat;
use ritsu::io::{PollRead, PollWrite};
use std::{
    future::poll_fn,
    io::{self, IoSlice},
    pin::Pin,
    task::{ready, Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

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
        this.inner.poll_write(&mut this.state, cx, src)
    }
    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.inner.poll_write_vectored(&mut this.state, cx, src)
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.get_mut().inner.close_write())
    }
}

/// Gives any `tokio::io` stream Ritsu's AsyncRead and AsyncWrite.
///
/// Tokio's own sockets still need a running Tokio reactor. In-memory streams
/// and protocol layers do not. Ritsu's AsyncWrite has no flush, so call
/// [flush](Self::flush) when the inner writer buffers data. Cancelling a
/// pending call follows the inner stream's rules.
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

impl<T: AsyncWrite + Unpin> FromTokio<T> {
    /// Push buffered data to its destination. This can be cancelled and
    /// called again.
    pub async fn flush(&mut self) -> io::Result<()> {
        poll_fn(|cx| Pin::new(&mut self.0).poll_flush(cx)).await
    }
    /// Flush and shut down the writer. After cancellation, call it again.
    pub async fn shutdown(&mut self) -> io::Result<()> {
        poll_fn(|cx| Pin::new(&mut self.0).poll_shutdown(cx)).await
    }
}

impl<T: AsyncRead + Unpin + Send> ritsu::io::AsyncRead for FromTokio<T> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let mut dst = ReadBuf::new(dst);
        poll_fn(|cx| Pin::new(&mut self.0).poll_read(cx, &mut dst)).await?;
        Ok(dst.filled().len())
    }
}

impl<T: AsyncWrite + Unpin + Send> ritsu::io::AsyncWrite for FromTokio<T> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        poll_fn(|cx| Pin::new(&mut self.0).poll_write(cx, src)).await
    }
}
