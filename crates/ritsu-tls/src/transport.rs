//! How a stream provides its two directions.
use ritsu::{
    future::race,
    io::{sleep, AsyncRead, AsyncWrite, OwnedReadHalf, OwnedWriteHalf, Stream},
};
use std::{
    fmt,
    future::poll_fn,
    io,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
    time::Duration,
};

/// A byte stream whose directions work independently.
///
/// TLS receives while it sends, so that two peers with full buffers cannot
/// block each other. Ritsu's sockets, a pair of a reader and a writer, and
/// `TlsStream` itself implement this. Wrap any other stream in [`Unsplit`].
///
/// A pending read of the reader must not consume bytes. A pending write may have
/// written a prefix already, since pending writes are never dropped.
pub trait Transport: Send + 'static {
    /// Receives ciphertext.
    type Reader: AsyncRead + 'static;
    /// Sends ciphertext.
    type Writer: AsyncWrite + 'static;

    /// Separate the directions. Neither may wait for the other.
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
/// The directions take turns. A waiting one gives up the stream as soon as the
/// other wants it, after 2 ms at first and at most 64 ms while both are blocked.
/// Neither can therefore stop the other, but progress can be this late.
///
/// Giving up drops a pending read or write. Unlike other transports, this one
/// needs a stream that keeps the contract of `AsyncWrite` as well. A dropped
/// write must have written nothing. Otherwise a record could be torn, which the
/// peer detects.
#[derive(Debug)]
pub struct Unsplit<S>(pub S);

impl<S: AsyncRead + AsyncWrite + 'static> Transport for Unsplit<S> {
    type Reader = UnsplitHalf<S>;
    type Writer = UnsplitHalf<S>;

    fn into_halves(self) -> (Self::Reader, Self::Writer) {
        let home = Arc::new(Mutex::new(Home {
            stream: Some(self.0),
            next: None,
            waiting: [None, None],
            holder: None,
        }));
        let half = |side| UnsplitHalf {
            home: home.clone(),
            side,
        };
        (half(0), half(1))
    }
}

/// One direction of an [`Unsplit`] stream.
pub struct UnsplitHalf<S> {
    home: Arc<Mutex<Home<S>>>,
    side: usize,
}

impl<S> fmt::Debug for UnsplitHalf<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnsplitHalf(..)")
    }
}

struct Home<S> {
    /// Absent while one side uses it.
    stream: Option<S>,
    /// The side that was waiting when the stream was last returned.
    next: Option<usize>,
    waiting: [Option<Waker>; 2],
    /// Woken when another side begins to wait for the stream in use.
    holder: Option<Waker>,
}

fn wake(waker: Option<Waker>) {
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// A place in the queue, left on drop.
struct Turn<'a, S> {
    home: &'a Mutex<Home<S>>,
    side: usize,
}

impl<S> Turn<'_, S> {
    fn poll(&self, cx: &mut Context<'_>) -> Poll<S> {
        let mut home = self.home.lock().unwrap();
        if home.next.is_none_or(|next| next == self.side) {
            if let Some(stream) = home.stream.take() {
                home.next = None;
                let old = home.waiting[self.side].take();
                drop(home);
                drop(old);
                return Poll::Ready(stream);
            }
        }
        let old = home.waiting[self.side].replace(cx.waker().clone());
        let holder = home.holder.take();
        drop(home);
        drop(old);
        wake(holder);
        Poll::Pending
    }
}

impl<S> Drop for Turn<'_, S> {
    fn drop(&mut self) {
        let mut home = self.home.lock().unwrap();
        let old = home.waiting[self.side].take();
        // Pass on a turn that will not be used.
        let other = (home.next == Some(self.side)).then(|| {
            home.next = None;
            home.waiting[1 - self.side].take()
        });
        drop(home);
        drop(old);
        wake(other.flatten());
    }
}

/// Exclusive use of the stream, which returns home on drop.
struct Loan<'a, S> {
    home: &'a Mutex<Home<S>>,
    side: usize,
    stream: Option<S>,
}

impl<S> Drop for Loan<'_, S> {
    fn drop(&mut self) {
        let mut home = self.home.lock().unwrap();
        home.stream = self.stream.take();
        let old = home.holder.take();
        let other = home.waiting[1 - self.side].take();
        home.next = other.is_some().then_some(1 - self.side);
        drop(home);
        drop(old);
        wake(other);
    }
}

impl<S> Loan<'_, S> {
    /// Wait until the other side wants the stream.
    async fn wanted(home: &Mutex<Home<S>>, side: usize) {
        poll_fn(|cx| {
            let mut home = home.lock().unwrap();
            if home.waiting[1 - side].is_some() {
                return Poll::Ready(());
            }
            let old = home.holder.replace(cx.waker().clone());
            drop(home);
            drop(old);
            Poll::Pending
        })
        .await
    }
}

enum Operation<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
    Flush,
    Close,
}

impl<S: AsyncRead + AsyncWrite> UnsplitHalf<S> {
    async fn run(&mut self, mut operation: Operation<'_>) -> io::Result<usize> {
        const FIRST: Duration = Duration::from_millis(2);
        const LONGEST: Duration = Duration::from_millis(64);
        let (home, side) = (&*self.home, self.side);
        let mut slice = FIRST;
        loop {
            let turn = Turn { home, side };
            let stream = poll_fn(|cx| turn.poll(cx)).await;
            let mut loan = Loan {
                home,
                side,
                stream: Some(stream),
            };
            let stream = loan.stream.as_mut().expect("present until drop");
            let attempt = async {
                Some(match &mut operation {
                    Operation::Read(dst) => stream.read(dst).await,
                    Operation::Write(src) => stream.write(src).await,
                    Operation::Flush => stream.flush().await.map(|()| 0),
                    Operation::Close => stream.close_write().await.map(|()| 0),
                })
            };
            let interruption = async {
                Loan::wanted(home, side).await;
                sleep(slice).await;
                None
            };
            if let Some(result) = race(attempt, interruption).await {
                return result;
            }
            slice = LONGEST.min(2 * slice);
        }
    }
}

impl<S: AsyncRead + AsyncWrite> AsyncRead for UnsplitHalf<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.run(Operation::Read(dst)).await
    }
}

impl<S: AsyncRead + AsyncWrite> AsyncWrite for UnsplitHalf<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.run(Operation::Write(src)).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.run(Operation::Flush).await.map(drop)
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.run(Operation::Close).await.map(drop)
    }
}
