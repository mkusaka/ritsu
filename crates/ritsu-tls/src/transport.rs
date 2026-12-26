//! How a stream provides its two directions.
use ritsu::{
    io::{AsyncRead, AsyncWrite, OwnedReadHalf, OwnedWriteHalf, Stream},
    primitives::{OwnedPermit, Semaphore},
};
use std::{
    fmt, io,
    sync::{Arc, Mutex},
};

/// A byte stream whose directions work independently.
///
/// TLS receives while it sends, so that two peers with full buffers cannot
/// block each other. Ritsu's sockets, a pair of a reader and a writer, and
/// `TlsStream` itself implement this. Wrap any other stream in [`Unsplit`].
///
/// A pending read of the reader must not consume bytes. The writer has no such
/// requirement, since its pending operations are never dropped.
pub trait Transport: Send + 'static {
    /// Receives ciphertext.
    type Reader: AsyncRead + 'static;
    /// Sends ciphertext.
    type Writer: AsyncWrite + 'static;

    /// False if a pending read blocks writes. Reads then wait until all
    /// pending records are sent.
    const FULL_DUPLEX: bool = true;

    /// Separate the directions.
    fn into_halves(self) -> (Self::Reader, Self::Writer);
}

impl Transport for Stream {
    type Reader = OwnedReadHalf<Self>;
    type Writer = OwnedWriteHalf<Self>;

    fn into_halves(self) -> (Self::Reader, Self::Writer) {
        self.into_split()
    }
}

#[cfg(unix)]
impl Transport for ritsu::io::UnixStream {
    type Reader = OwnedReadHalf<Self>;
    type Writer = OwnedWriteHalf<Self>;

    fn into_halves(self) -> (Self::Reader, Self::Writer) {
        self.into_split()
    }
}

impl<R: AsyncRead + 'static, W: AsyncWrite + 'static> Transport for (R, W) {
    type Reader = R;
    type Writer = W;

    fn into_halves(self) -> (R, W) {
        self
    }
}

/// Adapts a stream that cannot be split.
///
/// The directions take turns, and each holds the stream while it waits. A
/// read therefore waits until pending records are sent. Do not use the halves
/// of such a TLS stream concurrently, because a waiting read blocks writes
/// until data arrives.
#[derive(Debug)]
pub struct Unsplit<S>(pub S);

impl<S: AsyncRead + AsyncWrite + 'static> Transport for Unsplit<S> {
    type Reader = UnsplitHalf<S>;
    type Writer = UnsplitHalf<S>;
    const FULL_DUPLEX: bool = false;

    fn into_halves(self) -> (Self::Reader, Self::Writer) {
        let home = Arc::new(Home {
            turn: Semaphore::new(1),
            stream: Mutex::new(Some(self.0)),
        });
        (UnsplitHalf(home.clone()), UnsplitHalf(home))
    }
}

/// One direction of an [`Unsplit`] stream.
pub struct UnsplitHalf<S>(Arc<Home<S>>);

impl<S> fmt::Debug for UnsplitHalf<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnsplitHalf(..)")
    }
}

struct Home<S> {
    turn: Semaphore,
    stream: Mutex<Option<S>>,
}

/// Exclusive use of the stream, which returns home on drop.
struct Loan<'a, S> {
    home: &'a Home<S>,
    stream: Option<S>,
    // Released after the destructor has put the stream back.
    _turn: OwnedPermit,
}

impl<S> Drop for Loan<'_, S> {
    fn drop(&mut self) {
        *self.home.stream.lock().unwrap() = self.stream.take();
    }
}

impl<S> Loan<'_, S> {
    fn stream(&mut self) -> &mut S {
        self.stream.as_mut().expect("present until drop")
    }
}

impl<S> UnsplitHalf<S> {
    async fn borrow(&self) -> Loan<'_, S> {
        let turn = self.0.turn.acquire().await;
        Loan {
            home: &self.0,
            stream: self.0.stream.lock().unwrap().take(),
            _turn: turn,
        }
    }
}

impl<S: AsyncRead> AsyncRead for UnsplitHalf<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.borrow().await.stream().read(dst).await
    }
}

impl<S: AsyncWrite> AsyncWrite for UnsplitHalf<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.borrow().await.stream().write(src).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.borrow().await.stream().flush().await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.borrow().await.stream().close_write().await
    }
}
