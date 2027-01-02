//! Independent read and write halves of a socket stream.
use super::{AsyncRead, AsyncWrite, PollRead, PollState, PollWrite, TcpStream, Transfer};
use socket::{Share, Socket};
use std::{
    fmt,
    io::{self, IoSlice, IoSliceMut},
    net::Shutdown,
    sync::Arc,
    task::{Context, Poll},
};

mod socket {
    //! Private to this crate, so only Ritsu's streams can be split.
    use super::super::Async;
    use std::{
        io::{self, IoSlice, IoSliceMut, Read, Write},
        net::Shutdown,
        ops::Deref,
        sync::Arc,
    };

    #[cfg(unix)]
    pub trait Pollable: std::os::fd::AsFd + Send + Sync + 'static {}
    #[cfg(unix)]
    impl<T: std::os::fd::AsFd + Send + Sync + 'static> Pollable for T {}
    #[cfg(not(unix))]
    pub trait Pollable: Send + Sync + 'static {}
    #[cfg(not(unix))]
    impl<T: Send + Sync + 'static> Pollable for T {}

    /// Operations a splittable stream runs on its shared descriptor.
    pub trait Socket: Send + Sync + 'static {
        type Handle: Pollable;
        fn source(&self) -> &Async<Self::Handle>;
        fn receive(handle: &Self::Handle, dst: &mut [u8]) -> io::Result<usize>;
        fn receive_vectored(handle: &Self::Handle, dst: &mut [IoSliceMut<'_>])
            -> io::Result<usize>;
        fn transmit(handle: &Self::Handle, src: &[u8]) -> io::Result<usize>;
        fn transmit_vectored(handle: &Self::Handle, src: &[IoSlice<'_>]) -> io::Result<usize>;
        fn stop(handle: &Self::Handle, how: Shutdown) -> io::Result<()>;
    }

    macro_rules! socket {
        ($stream:ty, $handle:ty) => {
            impl Socket for $stream {
                type Handle = $handle;
                fn source(&self) -> &Async<$handle> {
                    &self.0
                }
                fn receive(mut handle: &$handle, dst: &mut [u8]) -> io::Result<usize> {
                    handle.read(dst)
                }
                fn receive_vectored(
                    mut handle: &$handle,
                    dst: &mut [IoSliceMut<'_>],
                ) -> io::Result<usize> {
                    handle.read_vectored(dst)
                }
                fn transmit(mut handle: &$handle, src: &[u8]) -> io::Result<usize> {
                    handle.write(src)
                }
                fn transmit_vectored(
                    mut handle: &$handle,
                    src: &[IoSlice<'_>],
                ) -> io::Result<usize> {
                    handle.write_vectored(src)
                }
                fn stop(handle: &$handle, how: Shutdown) -> io::Result<()> {
                    handle.shutdown(how)
                }
            }
        };
    }
    socket!(super::TcpStream, std::net::TcpStream);
    #[cfg(unix)]
    socket!(super::super::UnixStream, std::os::unix::net::UnixStream);

    /// How a half holds its stream, by reference or by shared ownership.
    pub trait Share: Deref<Target = Self::Stream> + Send {
        type Stream: Socket;
        const SHUTDOWN_ON_DROP: bool;
    }
    impl<S: Socket> Share for &S {
        type Stream = S;
        const SHUTDOWN_ON_DROP: bool = false;
    }
    impl<S: Socket> Share for Arc<S> {
        type Stream = S;
        const SHUTDOWN_ON_DROP: bool = true;
    }
}

/// Read half of a stream. [TcpStream::split] borrows the stream and returns
/// `ReadHalf<&TcpStream>`. See [OwnedReadHalf] for the owned form.
#[derive(Debug)]
pub struct ReadHalf<P>(P);

/// Write half of a stream. [TcpStream::split] borrows the stream and returns
/// `WriteHalf<&TcpStream>`, which does not shut down on drop. See
/// [OwnedWriteHalf] for the owned form, which does.
#[derive(Debug)]
pub struct WriteHalf<P: Share> {
    stream: P,
    shutdown_on_drop: bool,
}

/// Read half returned by [TcpStream::into_split]. The socket closes after both
/// halves are dropped. Dropping only this half leaves writes open.
pub type OwnedReadHalf<S = TcpStream> = ReadHalf<Arc<S>>;

/// Write half returned by [TcpStream::into_split]. Dropping it shuts down the
/// write direction, so the peer observes EOF while the read half continues.
/// Cancelling a task that owns this half therefore also sends EOF. Use
/// [forget](WriteHalf::forget) to keep the direction open.
pub type OwnedWriteHalf<S = TcpStream> = WriteHalf<Arc<S>>;

impl<P: Share> Drop for WriteHalf<P> {
    fn drop(&mut self) {
        if self.shutdown_on_drop {
            let _ = self.shutdown();
        }
    }
}

pub(super) fn borrow<S: Socket>(stream: &S) -> (ReadHalf<&S>, WriteHalf<&S>) {
    (ReadHalf(stream), WriteHalf::new(stream))
}

pub(super) fn own<S: Socket>(stream: S) -> (OwnedReadHalf<S>, OwnedWriteHalf<S>) {
    let stream = Arc::new(stream);
    (ReadHalf(stream.clone()), WriteHalf::new(stream))
}

/// The two halves came from different streams. Both are returned unchanged.
pub struct ReuniteError<S: Socket>(pub OwnedReadHalf<S>, pub OwnedWriteHalf<S>);

impl<S: Socket> fmt::Debug for ReuniteError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReuniteError(..)")
    }
}
impl<S: Socket> fmt::Display for ReuniteError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("halves belong to different streams")
    }
}
impl<S: Socket> std::error::Error for ReuniteError<S> {}

impl<S: Socket> OwnedReadHalf<S> {
    /// Rebuild the stream without shutting down either direction, for
    /// example to call [TcpStream::close_gracefully]. Fails if the halves came
    /// from different streams.
    pub fn reunite(self, write: OwnedWriteHalf<S>) -> Result<S, ReuniteError<S>> {
        if !Arc::ptr_eq(&self.0, &write.stream) {
            return Err(ReuniteError(self, write));
        }
        write.forget();
        // Neither half can be cloned, so this is now the only owner.
        Ok(Arc::into_inner(self.0).expect("one read half and one write half"))
    }
}

impl<S: Socket> OwnedWriteHalf<S> {
    /// Rebuild the stream. The read half has the same method.
    pub fn reunite(self, read: OwnedReadHalf<S>) -> Result<S, ReuniteError<S>> {
        read.reunite(self)
    }

    /// Release this half without shutting down the write direction. The
    /// peer sees EOF only when the read half is dropped.
    pub fn forget(mut self) {
        self.shutdown_on_drop = false;
    }
}

impl<P: Share> ReadHalf<P> {
    /// Read a prefix. Zero on a nonempty buffer means EOF, and an empty one
    /// returns at once. Cancellation consumes nothing.
    pub async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        let source = self.0.source();
        source.read_with(|fd| P::Stream::receive(fd, dst)).await
    }

    /// Read a prefix into several buffers. Cancellation consumes nothing.
    pub async fn read_vectored(&mut self, dst: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
        if dst.iter().all(|part| part.is_empty()) {
            return Ok(0);
        }
        let source = self.0.source();
        source
            .read_with(|fd| P::Stream::receive_vectored(fd, dst))
            .await
    }

    /// Read until the slice is full. Fails with UnexpectedEof if the stream ends
    /// before. Use [Transfer] to keep the progress after a drop.
    pub async fn read_exact(&mut self, dst: &mut [u8]) -> io::Result<()> {
        Transfer::new(dst).read_exact(self).await
    }
}

impl<P: Share> WriteHalf<P> {
    fn new(stream: P) -> Self {
        Self {
            stream,
            shutdown_on_drop: P::SHUTDOWN_ON_DROP,
        }
    }

    /// Write a possibly partial prefix. Cancellation while waiting writes
    /// nothing.
    pub async fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        let source = self.stream.source();
        source.write_with(|fd| P::Stream::transmit(fd, src)).await
    }

    /// Write a possibly partial prefix of several buffers. Cancellation
    /// while waiting writes nothing.
    pub async fn write_vectored(&mut self, src: &[IoSlice<'_>]) -> io::Result<usize> {
        let source = self.stream.source();
        source
            .write_with(|fd| P::Stream::transmit_vectored(fd, src))
            .await
    }

    /// Write the whole slice. After an error or a drop an unknown part has been
    /// written. Use [Transfer] to know it and go on.
    pub async fn write_all(&mut self, src: &[u8]) -> io::Result<()> {
        Transfer::new(src).write_all(self).await
    }

    /// Send EOF without waiting for the peer. Later writes fail. An already
    /// disconnected socket counts as success.
    pub fn shutdown(&self) -> io::Result<()> {
        close_write(&*self.stream)
    }
}

/// Access socket options and addresses.
impl<P: Share> AsRef<P::Stream> for ReadHalf<P> {
    fn as_ref(&self) -> &P::Stream {
        &self.0
    }
}
/// Access socket options and addresses.
impl<P: Share> AsRef<P::Stream> for WriteHalf<P> {
    fn as_ref(&self) -> &P::Stream {
        &self.stream
    }
}

impl<P: Share> AsyncRead for ReadHalf<P> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        Self::read(self, dst).await
    }
    async fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> io::Result<usize> {
        let source = self.0.source();
        source
            .read_with(|fd| {
                super::append::append_window(
                    dst,
                    limit.min(super::append::SOCKET_WINDOW),
                    |space| P::Stream::receive(fd, space),
                )
            })
            .await
    }
    fn read_append_window(&self) -> usize {
        super::append::SOCKET_WINDOW
    }
}
impl<P: Share> AsyncWrite for WriteHalf<P> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        Self::write(self, src).await
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [IoSlice<'a>]) -> io::Result<usize> {
        Self::write_vectored(self, parts).await
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.shutdown()
    }
}

pub(super) fn close_write<S: Socket>(stream: &S) -> io::Result<()> {
    match S::stop(stream.source().get_ref(), Shutdown::Write) {
        Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
        result => result,
    }
}

impl<P: Share> PollRead for ReadHalf<P> {
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if dst.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let source = self.0.source();
        #[cfg(target_os = "linux")]
        let asked = dst.len();
        let read = |fd: &_| P::Stream::receive(fd, dst);
        #[cfg(target_os = "linux")]
        return source.poll_epoll_stream(state, cx, asked, read);
        #[cfg(target_os = "macos")]
        return source.poll_stream_read(state, cx, read);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        source.poll_read_with(state, cx, read)
    }
}

impl<P: Share> PollWrite for WriteHalf<P> {
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let source = self.stream.source();
        source.poll_write_with(state, cx, |fd| P::Stream::transmit(fd, src))
    }
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let source = self.stream.source();
        source.poll_write_with(state, cx, |fd| P::Stream::transmit_vectored(fd, src))
    }
    fn poll_close_write(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.shutdown())
    }
}

// Not for every Socket at once, which would exclude references to other streams.
macro_rules! poll_stream {
    ($stream:ty) => {
        impl PollRead for $stream {
            fn poll_read(
                &mut self,
                state: &mut PollState,
                cx: &mut Context<'_>,
                dst: &mut [u8],
            ) -> Poll<io::Result<usize>> {
                ReadHalf(&*self).poll_read(state, cx, dst)
            }
        }
        impl PollWrite for $stream {
            fn poll_write(
                &mut self,
                state: &mut PollState,
                cx: &mut Context<'_>,
                src: &[u8],
            ) -> Poll<io::Result<usize>> {
                WriteHalf::new(&*self).poll_write(state, cx, src)
            }
            fn poll_write_vectored(
                &mut self,
                state: &mut PollState,
                cx: &mut Context<'_>,
                src: &[IoSlice<'_>],
            ) -> Poll<io::Result<usize>> {
                WriteHalf::new(&*self).poll_write_vectored(state, cx, src)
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
poll_stream!(TcpStream);
#[cfg(unix)]
poll_stream!(super::UnixStream);
