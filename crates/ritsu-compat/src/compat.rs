//! The wrapper shared by every integration.
use ritsu::io::{PollState, PollWrite};
use std::{
    io::{self, IoSlice},
    task::{Context, Poll},
};

pub(crate) fn bounded(
    result: Poll<io::Result<usize>>,
    offered: impl FnOnce() -> usize,
) -> Poll<io::Result<usize>> {
    match result {
        Poll::Ready(Ok(n)) if n > offered() => Poll::Ready(Err(io::ErrorKind::InvalidData.into())),
        result => result,
    }
}

/// A pending foreign read is not necessarily an observation of an idle stream.
#[cfg(any(feature = "futures-io", feature = "tokio-io"))]
pub(crate) fn on_pending_look<T>(result: Poll<T>, look: impl FnOnce() -> Poll<T>) -> Poll<T> {
    if result.is_pending() && ritsu::coop::looks() {
        look()
    } else {
        result
    }
}

pub(crate) fn offered(parts: &[IoSlice<'_>]) -> usize {
    parts
        .iter()
        .fold(0usize, |sum, part| sum.saturating_add(part.len()))
}

/// Gives a Ritsu stream or stream half the I/O traits of the enabled
/// features: `futures_io`, `tokio::io` and `hyper::rt`.
///
/// The wrapper stores the wait registrations. A pending single read or write
/// has transferred no caller bytes. A count beyond the offered buffers returns
/// `InvalidData`. Dropping the wrapper cancels its waits. Flush, close and
/// shutdown forward to the stream. On sockets flush does nothing, and close and
/// shutdown send EOF without waiting for the peer. One task can read while another writes
/// through the split helpers of either ecosystem, or through a wrapper for
/// each half of [Stream::into_split](ritsu::io::TcpStream::into_split).
///
/// With `tokio-io`, keep a Tokio `BufWriter` over a Ritsu socket. Flush at
/// protocol boundaries. These I/O utilities do not start a Tokio runtime.
///
/// ```
/// # #[cfg(feature = "tokio-io")]
/// # {
/// use ritsu::io::{TcpListener, TcpStream};
/// use ritsu_compat::Compat;
/// use tokio::io::{AsyncWriteExt, BufWriter};
///
/// ritsu::LocalExecutor::new().run_until(async {
///     let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
///     let stream = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
///     let mut writer = BufWriter::new(Compat::new(stream));
///     writer.write_all(b"ping").await.unwrap();
///     writer.flush().await.unwrap();
///     let (mut peer, _) = listener.accept().await.unwrap();
///     let mut buf = [0; 4];
///     peer.read_exact(&mut buf).await.unwrap();
///     assert_eq!(&buf, b"ping");
/// });
/// # }
/// ```
#[derive(Debug)]
pub struct Compat<T> {
    pub(crate) inner: T,
    pub(crate) state: PollState,
    #[cfg(feature = "hyper")]
    pub(crate) offer: crate::hyper::Offer,
}

impl<T> Compat<T> {
    /// Wrap a stream. This does not allocate.
    pub fn new(inner: T) -> Self {
        Self {
            inner,
            state: PollState::new(),
            #[cfg(feature = "hyper")]
            offer: Default::default(),
        }
    }

    /// Borrow the stream, for example to read its address.
    pub fn get_ref(&self) -> &T {
        &self.inner
    }

    /// Borrow the stream mutably.
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.inner
    }

    /// Return the stream and cancel pending waits. No data is lost because
    /// the wrapper never reads ahead.
    pub fn into_inner(self) -> T {
        self.inner
    }
}

impl<T: PollWrite> Compat<T> {
    pub(crate) fn write_checked(
        &mut self,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        bounded(self.inner.poll_write(&mut self.state, cx, src), || {
            src.len()
        })
    }

    pub(crate) fn write_vectored_checked(
        &mut self,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        bounded(
            self.inner.poll_write_vectored(&mut self.state, cx, src),
            || offered(src),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{pin::Pin, task::Waker};

    struct Count(usize);

    impl PollWrite for Count {
        fn poll_write(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(self.0))
        }
        fn poll_write_vectored(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
            _: &[IoSlice<'_>],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(self.0))
        }
        fn poll_close_write(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    macro_rules! write_counts {
        ($name:ident, $writer:path) => {
            #[test]
            fn $name() {
                use $writer as Write;
                let cx = &mut Context::from_waker(Waker::noop());
                let parts = [IoSlice::new(b"ab"), IoSlice::new(b"c")];
                for n in [0, 2, 3, 4] {
                    let mut stream = Compat::new(Count(n));
                    let plain = Write::poll_write(Pin::new(&mut stream), cx, b"ab");
                    let vectored = Write::poll_write_vectored(Pin::new(&mut stream), cx, &parts);
                    for (result, limit) in [(plain, 2), (vectored, 3)] {
                        if n > limit {
                            assert!(matches!(result, Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::InvalidData));
                        } else {
                            assert!(matches!(result, Poll::Ready(Ok(count)) if count == n));
                        }
                    }
                }
            }
        };
    }
    #[cfg(any(feature = "futures-io", feature = "tokio-io"))]
    macro_rules! reverse_write_counts {
        ($name:ident, $adapter:path, $writer:path, $close:ident) => {
            impl $writer for Count {
                fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[u8]) -> Poll<io::Result<usize>> {
                    Poll::Ready(Ok(self.0))
                }
                fn poll_write_vectored(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[IoSlice<'_>]) -> Poll<io::Result<usize>> {
                    Poll::Ready(Ok(self.0))
                }
                fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                    Poll::Ready(Ok(()))
                }
                fn $close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                    Poll::Ready(Ok(()))
                }
            }

            #[test]
            fn $name() {
                use $adapter as Adapter;
                use ritsu::io::AsyncWrite;
                use std::{future::Future, pin::pin};
                let mut writer = Adapter::new(Count(4));
                let cx = &mut Context::from_waker(Waker::noop());
                let parts = [IoSlice::new(b"ab"), IoSlice::new(b"c")];
                let one = pin!(writer.write(b"ab")).poll(cx);
                let many = pin!(writer.write_vectored(&parts)).poll(cx);
                for result in [one, many] {
                    assert!(matches!(result, Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::InvalidData));
                }
            }
        };
    }
    #[cfg(feature = "futures-io")]
    write_counts!(futures_write_counts, futures_io::AsyncWrite);
    #[cfg(feature = "tokio-io")]
    write_counts!(tokio_write_counts, tokio::io::AsyncWrite);
    #[cfg(feature = "hyper")]
    write_counts!(hyper_write_counts, hyper::rt::Write);
    #[cfg(feature = "futures-io")]
    reverse_write_counts!(
        from_futures_write_counts,
        crate::FromFutures,
        futures_io::AsyncWrite,
        poll_close
    );
    #[cfg(feature = "tokio-io")]
    reverse_write_counts!(
        from_tokio_write_counts,
        crate::FromTokio,
        tokio::io::AsyncWrite,
        poll_shutdown
    );

    #[cfg(feature = "futures-io")]
    #[test]
    fn from_futures_read_counts() {
        use ritsu::io::AsyncRead;
        use std::{future::Future, pin::pin};
        struct Count(usize);
        impl futures_io::AsyncRead for Count {
            fn poll_read(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
                _: &mut [u8],
            ) -> Poll<io::Result<usize>> {
                Poll::Ready(Ok(self.0))
            }
        }
        let mut reader = crate::FromFutures::new(Count(4));
        let mut dst = [0; 3];
        let result = pin!(reader.read(&mut dst)).poll(&mut Context::from_waker(Waker::noop()));
        assert!(matches!(result, Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::InvalidData));
    }
}
