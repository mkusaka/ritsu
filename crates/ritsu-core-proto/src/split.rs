//! Independent read and write halves of a stream, with the names and the meaning of `ritsu::io`.
//!
//! Each side of a stream has one half, and its operations need `&mut`. So they wait alone and
//! cost the same as those of the whole stream.
use crate::{
    base::{append_from, AsyncRead, AsyncWrite, PollRead, PollState, PollWrite},
    net::TcpStream,
    source::{is_short, Io, Side},
    unix::UnixStream,
};
use std::{
    cell::Cell,
    fmt,
    future::{poll_fn, Future},
    io::{self, IoSlice, IoSliceMut, Read, Write},
    net::Shutdown,
    ops::Deref,
    sync::Arc,
    task::{ready, Context, Poll},
};

mod sealed {
    use super::*;

    /// A stream whose halves can be used at the same time. Private, so only those of this
    /// crate are.
    pub trait Stream: Send + Sync + 'static {
        type Handle: std::os::fd::AsFd + Send + Sync + 'static;
        /// Whether a short transfer means that nothing is left, see `source`.
        const TRUSTS_SHORT: bool;
        fn io(&self) -> &Io<Self::Handle>;
        fn read(handle: &Self::Handle, parts: &mut [IoSliceMut<'_>]) -> io::Result<usize>;
        fn write(handle: &Self::Handle, parts: &[IoSlice<'_>]) -> io::Result<usize>;
        fn stop(handle: &Self::Handle, how: Shutdown) -> io::Result<()>;
    }

    macro_rules! stream {
        ($stream:ty, $handle:ty, $trusts_short:expr) => {
            impl Stream for $stream {
                type Handle = $handle;
                const TRUSTS_SHORT: bool = $trusts_short;
                fn io(&self) -> &Io<$handle> {
                    &self.0
                }
                fn read(mut handle: &$handle, parts: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
                    match parts {
                        [one] => handle.read(one),
                        parts => handle.read_vectored(parts),
                    }
                }
                fn write(mut handle: &$handle, parts: &[IoSlice<'_>]) -> io::Result<usize> {
                    match parts {
                        [one] => handle.write(one),
                        parts => handle.write_vectored(parts),
                    }
                }
                fn stop(handle: &$handle, how: Shutdown) -> io::Result<()> {
                    handle.shutdown(how)
                }
            }
        };
    }
    stream!(TcpStream, std::net::TcpStream, true);
    stream!(UnixStream, std::os::unix::net::UnixStream, false);

    /// How a half holds its stream, by reference or by shared ownership.
    pub trait Share: Deref<Target = Self::Stream> + Send {
        type Stream: Stream;
        const SHUTDOWN_ON_DROP: bool;
    }
    impl<S: Stream> Share for &S {
        type Stream = S;
        const SHUTDOWN_ON_DROP: bool = false;
    }
    impl<S: Stream> Share for Arc<S> {
        type Stream = S;
        const SHUTDOWN_ON_DROP: bool = true;
    }
}
use sealed::Share;
pub(crate) use sealed::Stream;

/// The read half of a stream. [`TcpStream::split`] borrows the stream and returns
/// `ReadHalf<&TcpStream>`, and [`TcpStream::into_split`] an [`OwnedReadHalf`].
pub struct ReadHalf<P>(P);

/// The write half of a stream. A borrowed one does not shut the stream down on drop, an
/// [`OwnedWriteHalf`] does.
pub struct WriteHalf<P: Share> {
    stream: P,
    shutdown_on_drop: bool,
}

/// The read half returned by [`TcpStream::into_split`]. The socket closes after both halves are
/// dropped. Dropping only this one leaves writes open.
pub type OwnedReadHalf<S = TcpStream> = ReadHalf<Arc<S>>;

/// The write half returned by [`TcpStream::into_split`]. Dropping it shuts down the write
/// direction, so the peer sees the end while the read half continues. Cancelling a task that owns
/// it therefore sends the end as well. Use [`forget`](WriteHalf::forget) to keep the direction
/// open.
pub type OwnedWriteHalf<S = TcpStream> = WriteHalf<Arc<S>>;

pub(crate) fn borrow<S: Stream>(stream: &mut S) -> (ReadHalf<&S>, WriteHalf<&S>) {
    let stream = &*stream;
    (ReadHalf(stream), WriteHalf::new(stream))
}

pub(crate) fn own<S: Stream>(stream: S) -> (OwnedReadHalf<S>, OwnedWriteHalf<S>) {
    let stream = Arc::new(stream);
    (ReadHalf(stream.clone()), WriteHalf::new(stream))
}

// The futures below are made by hand and not from nested async functions, which keep a copy of
// each argument at each level. A connection that waits holds one of them.

/// Rust 1.101 std/sys/fd/unix.rs caps Linux and Apple calls at 1,024 parts.
/// Elsewhere count only the POSIX minimum: undercounting just costs a retry.
fn asked(sizes: impl Iterator<Item = usize>) -> usize {
    let limit = if cfg!(any(target_os = "linux", target_os = "macos")) {
        1024
    } else {
        16
    };
    sizes.take(limit).sum()
}

/// A short read ends the turn of a task only below this size. After a longer one the peer is
/// often still sending. Whoever waited then for the next edge gave its place in the queue away once
/// for each window of a bulk body, and the first messages of a connection, whose window is still
/// small, took several rounds more. One more call costs little beside that many bytes.
const SMALL_READ: usize = 1024;

/// The caller has the only way to read.
pub(crate) fn poll_read<S: Stream>(
    stream: &S,
    context: &mut Context<'_>,
    parts: &mut [IoSliceMut<'_>],
) -> Poll<io::Result<usize>> {
    // Linux answers a read of nothing with EAGAIN if nothing is there, and macOS with zero.
    if parts.iter().all(|part| part.is_empty()) {
        return Poll::Ready(Ok(0));
    }
    let asked = asked(parts.iter().map(|part| part.len()));
    let is_drained = |count: &usize| S::TRUSTS_SHORT && is_short(*count, asked.min(SMALL_READ));
    let read = |handle: &S::Handle| S::read(handle, parts);
    let io = stream.io();
    io.poll_alone(context, Side::Read, is_drained, read)
}

/// The caller has the only way to write.
pub(crate) fn poll_write<S: Stream>(
    stream: &S,
    context: &mut Context<'_>,
    parts: &[IoSlice<'_>],
) -> Poll<io::Result<usize>> {
    let asked = asked(parts.iter().map(|part| part.len()));
    let is_drained = |count: &usize| S::TRUSTS_SHORT && is_short(*count, asked);
    let write = |handle: &S::Handle| S::write(handle, parts);
    let io = stream.io();
    io.poll_alone(context, Side::Write, is_drained, write)
}

pub(crate) fn read<'a, S: Stream>(
    stream: &'a S,
    buffer: &'a mut [u8],
) -> impl Future<Output = io::Result<usize>> + Send + 'a {
    poll_fn(move |context| poll_read(stream, context, &mut [IoSliceMut::new(buffer)]))
}

pub(crate) fn write<'a, S: Stream>(
    stream: &'a S,
    bytes: &'a [u8],
) -> impl Future<Output = io::Result<usize>> + Send + 'a {
    poll_fn(move |context| poll_write(stream, context, &[IoSlice::new(bytes)]))
}

/// Append what has arrived. Nothing is allocated before that.
fn read_append<'a, S: Stream>(
    stream: &'a S,
    buffer: &'a mut Vec<u8>,
    limit: usize,
) -> impl Future<Output = io::Result<usize>> + Send + 'a {
    poll_fn(move |context| {
        if limit == 0 {
            return Poll::Ready(Ok(0));
        }
        // The space that the read got can be smaller than the limit.
        let asked = Cell::new(0);
        let is_drained =
            |count: &usize| S::TRUSTS_SHORT && is_short(*count, asked.get().min(SMALL_READ));
        let read = |handle: &S::Handle| {
            append_from(buffer, limit, |space| {
                asked.set(space.len());
                S::read(handle, &mut [IoSliceMut::new(space)])
            })
        };
        let io = stream.io();
        io.poll_alone(context, Side::Read, is_drained, read)
    })
}

/// Fill the buffer.
pub(crate) fn read_exact<'a, S: Stream>(
    stream: &'a S,
    buffer: &'a mut [u8],
) -> impl Future<Output = io::Result<()>> + Send + 'a {
    let mut filled = 0;
    poll_fn(move |context| {
        while filled < buffer.len() {
            let mut rest = [IoSliceMut::new(&mut buffer[filled..])];
            match ready!(poll_read(stream, context, &mut rest))? {
                0 => return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into())),
                count => filled += count,
            }
        }
        Poll::Ready(Ok(()))
    })
}

/// Send all bytes.
pub(crate) fn write_all<'a, S: Stream>(
    stream: &'a S,
    mut bytes: &'a [u8],
) -> impl Future<Output = io::Result<()>> + Send + 'a {
    poll_fn(move |context| {
        while !bytes.is_empty() {
            match ready!(poll_write(stream, context, &[IoSlice::new(bytes)]))? {
                0 => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                count => bytes = &bytes[count..],
            }
        }
        Poll::Ready(Ok(()))
    })
}

/// Send the end. One that is already disconnected counts as success.
pub(crate) fn close_write<S: Stream>(stream: &S) -> io::Result<()> {
    match S::stop(stream.io().get_ref(), Shutdown::Write) {
        Err(error) if error.kind() == io::ErrorKind::NotConnected => Ok(()),
        result => result,
    }
}

impl<P: Share> ReadHalf<P> {
    /// Read what is there, at least one byte unless the stream has ended or the buffer is
    /// empty. Dropping this loses nothing.
    pub fn read<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        read(&*self.0, buffer)
    }

    /// The same into several buffers, one after the other.
    pub fn read_vectored<'a>(
        &'a mut self,
        parts: &'a mut [IoSliceMut<'a>],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        poll_fn(move |context| poll_read(&*self.0, context, parts))
    }

    /// Fill the buffer. An earlier end is an error. Dropping this loses what was read.
    pub fn read_exact<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
    ) -> impl Future<Output = io::Result<()>> + Send + 'a {
        read_exact(&*self.0, buffer)
    }
}

impl<P: Share> WriteHalf<P> {
    fn new(stream: P) -> Self {
        Self {
            stream,
            shutdown_on_drop: P::SHUTDOWN_ON_DROP,
        }
    }

    /// Write some bytes from the front. Dropping this while it waits has written nothing.
    pub fn write<'a>(
        &'a mut self,
        bytes: &'a [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        write(&*self.stream, bytes)
    }

    /// The same from several buffers, one after the other.
    pub fn write_vectored<'a>(
        &'a mut self,
        parts: &'a [IoSlice<'a>],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        poll_fn(move |context| poll_write(&*self.stream, context, parts))
    }

    /// Write all bytes. After an error or a drop an unknown part has been written.
    pub fn write_all<'a>(
        &'a mut self,
        bytes: &'a [u8],
    ) -> impl Future<Output = io::Result<()>> + Send + 'a {
        write_all(&*self.stream, bytes)
    }

    /// Send the end without waiting for the peer. Later writes fail. An already disconnected
    /// socket counts as success.
    pub fn shutdown(&self) -> io::Result<()> {
        close_write(&*self.stream)
    }
}

impl<P: Share> Drop for WriteHalf<P> {
    fn drop(&mut self) {
        if self.shutdown_on_drop {
            let _ = self.shutdown();
        }
    }
}

/// Socket options and addresses.
impl<P: Share> AsRef<P::Stream> for ReadHalf<P> {
    fn as_ref(&self) -> &P::Stream {
        &self.0
    }
}
/// Socket options and addresses.
impl<P: Share> AsRef<P::Stream> for WriteHalf<P> {
    fn as_ref(&self) -> &P::Stream {
        &self.stream
    }
}

impl<S: Stream> OwnedReadHalf<S> {
    /// Put the stream together again without shutting down either direction. Fails if the
    /// halves came from different streams, and returns both.
    pub fn reunite(self, write: OwnedWriteHalf<S>) -> Result<S, ReuniteError<S>> {
        if !Arc::ptr_eq(&self.0, &write.stream) {
            return Err(ReuniteError(self, write));
        }
        write.forget();
        // Neither half can be cloned, so this is now the only owner.
        Ok(Arc::into_inner(self.0).expect("one read half and one write half"))
    }
}

impl<S: Stream> OwnedWriteHalf<S> {
    /// Put the stream together again. The read half has the same method.
    pub fn reunite(self, read: OwnedReadHalf<S>) -> Result<S, ReuniteError<S>> {
        read.reunite(self)
    }

    /// Release this half without shutting down the write direction. The peer sees the end only
    /// when the read half is dropped.
    pub fn forget(mut self) {
        self.shutdown_on_drop = false;
    }
}

/// The two halves came from different streams. Both are returned unchanged.
pub struct ReuniteError<S: Stream>(pub OwnedReadHalf<S>, pub OwnedWriteHalf<S>);

impl<S: Stream> fmt::Debug for ReuniteError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReuniteError(..)")
    }
}
impl<S: Stream> fmt::Display for ReuniteError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("halves belong to different streams")
    }
}
impl<S: Stream> std::error::Error for ReuniteError<S> {}

macro_rules! debug {
    ($($type:ty),*) => {$(
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($type)).field(self.0.get_ref()).finish()
            }
        }
    )*};
}
debug!(TcpStream, UnixStream);

// The traits of `ritsu`. A half waits alone, so its wait needs no place in the `PollState` of a
// caller. After such a state was dropped the task can be woken once for nothing.

impl<P: Share> AsyncRead for ReadHalf<P> {
    fn read<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        read(&*self.0, buffer)
    }
    fn read_append<'a>(
        &'a mut self,
        buffer: &'a mut Vec<u8>,
        limit: usize,
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        read_append(&*self.0, buffer, limit)
    }
}

impl<P: Share> AsyncWrite for WriteHalf<P> {
    fn write<'a>(
        &'a mut self,
        bytes: &'a [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        write(&*self.stream, bytes)
    }
    fn write_vectored<'a>(
        &'a mut self,
        parts: &'a [IoSlice<'a>],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        poll_fn(move |context| poll_write(&*self.stream, context, parts))
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    async fn close_write(&mut self) -> io::Result<()> {
        close_write(&*self.stream)
    }
}

impl<P: Share> PollRead for ReadHalf<P> {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        context: &mut Context<'_>,
        buffer: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        poll_read(&*self.0, context, &mut [IoSliceMut::new(buffer)])
    }
}

impl<P: Share> PollWrite for WriteHalf<P> {
    fn poll_write(
        &mut self,
        _: &mut PollState,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        poll_write(&*self.stream, context, &[IoSlice::new(bytes)])
    }
    fn poll_write_vectored(
        &mut self,
        _: &mut PollState,
        context: &mut Context<'_>,
        parts: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        poll_write(&*self.stream, context, parts)
    }
    fn poll_close_write(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(close_write(&*self.stream))
    }
}

// Not for every `Stream` at once, which would exclude references to other types.
macro_rules! whole_stream {
    ($stream:ty) => {
        impl AsyncRead for $stream {
            fn read<'a>(
                &'a mut self,
                buffer: &'a mut [u8],
            ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
                read(self, buffer)
            }
            fn read_append<'a>(
                &'a mut self,
                buffer: &'a mut Vec<u8>,
                limit: usize,
            ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
                read_append(self, buffer, limit)
            }
        }
        impl AsyncWrite for $stream {
            fn write<'a>(
                &'a mut self,
                bytes: &'a [u8],
            ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
                write(self, bytes)
            }
            fn write_vectored<'a>(
                &'a mut self,
                parts: &'a [IoSlice<'a>],
            ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
                poll_fn(move |context| poll_write(self, context, parts))
            }
            fn is_write_vectored(&self) -> bool {
                true
            }
            async fn close_write(&mut self) -> io::Result<()> {
                close_write(self)
            }
        }
        impl PollRead for $stream {
            fn poll_read(
                &mut self,
                state: &mut PollState,
                context: &mut Context<'_>,
                buffer: &mut [u8],
            ) -> Poll<io::Result<usize>> {
                borrow(self).0.poll_read(state, context, buffer)
            }
        }
        impl PollWrite for $stream {
            fn poll_write(
                &mut self,
                state: &mut PollState,
                context: &mut Context<'_>,
                bytes: &[u8],
            ) -> Poll<io::Result<usize>> {
                borrow(self).1.poll_write(state, context, bytes)
            }
            fn poll_write_vectored(
                &mut self,
                state: &mut PollState,
                context: &mut Context<'_>,
                parts: &[IoSlice<'_>],
            ) -> Poll<io::Result<usize>> {
                borrow(self).1.poll_write_vectored(state, context, parts)
            }
            fn poll_close_write(
                &mut self,
                _: &mut PollState,
                _: &mut Context<'_>,
            ) -> Poll<io::Result<()>> {
                Poll::Ready(close_write(self))
            }
        }
    };
}
whole_stream!(TcpStream);
whole_stream!(UnixStream);
