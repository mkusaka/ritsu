//! A mutable reference to a stream is a stream, so generic code can borrow one and give
//! it back. Forward every method. A default would hide what the stream can do.
use super::{AsyncBufRead, AsyncRead, AsyncWrite, OwnedBuffer, PollRead, PollState, PollWrite};
use crate::fs::AsyncSeek;
use std::{
    future::Future,
    io::{self, IoSlice, SeekFrom},
    task::{Context, Poll},
};

impl<T: AsyncRead + ?Sized> AsyncRead for &mut T {
    fn read<'a>(
        &'a mut self,
        dst: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        (**self).read(dst)
    }
    fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        (**self).read_append(dst, limit)
    }
    fn read_append_window(&self) -> usize {
        (**self).read_append_window()
    }
    fn read_owned(
        &mut self,
        buffer: OwnedBuffer,
    ) -> impl Future<Output = (io::Result<usize>, OwnedBuffer)> + Send + '_ {
        (**self).read_owned(buffer)
    }
}

impl<T: AsyncWrite + ?Sized> AsyncWrite for &mut T {
    fn write<'a>(
        &'a mut self,
        src: &'a [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        (**self).write(src)
    }
    fn write_vectored<'a>(
        &'a mut self,
        parts: &'a [IoSlice<'a>],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        (**self).write_vectored(parts)
    }
    fn is_write_vectored(&self) -> bool {
        (**self).is_write_vectored()
    }
    fn write_owned(
        &mut self,
        buffer: OwnedBuffer,
        count: usize,
    ) -> impl Future<Output = (io::Result<usize>, OwnedBuffer)> + Send + '_ {
        (**self).write_owned(buffer, count)
    }
    fn flush(&mut self) -> impl Future<Output = io::Result<()>> + Send + '_ {
        (**self).flush()
    }
    fn close_write(&mut self) -> impl Future<Output = io::Result<()>> + Send + '_ {
        (**self).close_write()
    }
}

impl<T: AsyncBufRead + ?Sized> AsyncBufRead for &mut T {
    fn fill_buf(&mut self) -> impl Future<Output = io::Result<&[u8]>> + Send + '_ {
        (**self).fill_buf()
    }
    fn consume(&mut self, length: usize) -> io::Result<()> {
        (**self).consume(length)
    }
}

impl<T: AsyncSeek + ?Sized> AsyncSeek for &mut T {
    fn seek(&mut self, position: SeekFrom) -> impl Future<Output = io::Result<u64>> + Send + '_ {
        (**self).seek(position)
    }
}

impl<T: PollRead + ?Sized> PollRead for &mut T {
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        (**self).poll_read(state, cx, dst)
    }
}

impl<T: PollWrite + ?Sized> PollWrite for &mut T {
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        (**self).poll_write(state, cx, src)
    }
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        (**self).poll_write_vectored(state, cx, src)
    }
    fn poll_flush(&mut self, state: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        (**self).poll_flush(state, cx)
    }
    fn poll_close_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        (**self).poll_close_write(state, cx)
    }
}
