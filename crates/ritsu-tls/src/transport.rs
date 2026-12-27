//! How a stream provides its two directions.
use ritsu::{
    future::race,
    io::{AsyncRead, AsyncWrite, OwnedReadHalf, OwnedWriteHalf, TcpStream},
    time::{now, sleep, Timer},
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

impl Transport for TcpStream {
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
/// The directions share the stream on demand. A waiting read lets a write try
/// at once. A blocked write lets go as soon as a read waits, unless it has only
/// just begun, for at most 16 ms. It then tries again after every completed read
/// and from time to time, at most 64 ms apart. Once an attempt has lasted 16 ms,
/// the next read gets the stream at once, however short it is and whenever it
/// comes. No rhythm of reads that give up early can therefore miss every turn.
///
/// Letting go drops a pending read or write. Unlike other transports, this one
/// needs a stream that keeps the contract of `AsyncWrite` as well. A dropped
/// write must have written nothing. Otherwise a record could be torn, which the
/// peer detects.
#[derive(Debug)]
pub struct Unsplit<S>(pub S);

impl<S: AsyncRead + AsyncWrite + 'static> Transport for Unsplit<S> {
    type Reader = UnsplitHalf<S>;
    type Writer = UnsplitHalf<S>;

    fn into_halves(self) -> (Self::Reader, Self::Writer) {
        let vectored = self.0.is_write_vectored();
        let home = Arc::new(Mutex::new(Home {
            stream: Some(self.0),
            next: None,
            waiting: [None, None],
            holder: None,
            reads: 0,
            paused: None,
        }));
        let half = |side| UnsplitHalf {
            home: home.clone(),
            side,
            vectored,
        };
        (half(READ), half(WRITE))
    }
}

const READ: usize = 0;
const WRITE: usize = 1;

/// One direction of an [`Unsplit`] stream.
pub struct UnsplitHalf<S> {
    home: Arc<Mutex<Home<S>>>,
    side: usize,
    // Asked once, because the other half may be using the stream.
    vectored: bool,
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
    /// Completed reads. A peer that sends has probably received as well.
    reads: u64,
    /// A blocked write waiting for the next completed read.
    paused: Option<Waker>,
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

/// Wait until a read completes after this many.
async fn next_read<S>(home: &Mutex<Home<S>>, seen: u64) {
    poll_fn(|cx| {
        let mut home = home.lock().unwrap();
        if home.reads != seen {
            return Poll::Ready(());
        }
        let old = home.paused.replace(cx.waker().clone());
        drop(home);
        drop(old);
        Poll::Pending
    })
    .await
}

impl<S> Loan<'_, S> {
    /// Wait until the other side waits for the stream.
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
    WriteVectored(&'a [io::IoSlice<'a>]),
    Flush,
    Close,
}

impl<S: AsyncRead + AsyncWrite> UnsplitHalf<S> {
    async fn run(&mut self, mut operation: Operation<'_>) -> io::Result<usize> {
        const FIRST: Duration = Duration::from_millis(2);
        const LONGEST_HOLD: Duration = Duration::from_millis(16);
        const LONGEST_PAUSE: Duration = Duration::from_millis(64);
        let (home, side) = (&*self.home, self.side);
        // Time that an attempt is sure to get. It grows, because an operation
        // may need several polls to complete.
        let mut hold = Duration::ZERO;
        let mut pause = FIRST;
        loop {
            let stream = {
                let turn = Turn { home, side };
                poll_fn(|cx| turn.poll(cx)).await
            };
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
                    Operation::WriteVectored(parts) => stream.write_vectored(parts).await,
                    Operation::Flush => stream.flush().await.map(|()| 0),
                    Operation::Close => stream.close_write().await.map(|()| 0),
                })
            };
            let end = now() + hold;
            let interruption = async {
                Loan::wanted(home, side).await;
                Timer::at(end).await;
                // Never let go for a side that has given up in the meantime.
                // It would come back too late, and find the next attempt just
                // begun. Hold on instead, and let go once it returns.
                Loan::wanted(home, side).await;
                None
            };
            if let Some(result) = race(attempt, interruption).await {
                drop(loan);
                if side == READ {
                    let mut home = home.lock().unwrap();
                    home.reads = home.reads.wrapping_add(1);
                    let paused = home.paused.take();
                    drop(home);
                    wake(paused);
                }
                return result;
            }
            let seen = home.lock().unwrap().reads;
            drop(loan);
            if side == WRITE {
                // Waiting in the queue would interrupt the read. Come back
                // later instead.
                race(sleep(pause), next_read(home, seen)).await;
                pause = LONGEST_PAUSE.min(2 * pause);
            }
            hold = LONGEST_HOLD.min(FIRST.max(2 * hold));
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
    async fn write_vectored<'a>(&'a mut self, parts: &'a [io::IoSlice<'a>]) -> io::Result<usize> {
        self.run(Operation::WriteVectored(parts)).await
    }
    fn is_write_vectored(&self) -> bool {
        self.vectored
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.run(Operation::Flush).await.map(drop)
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.run(Operation::Close).await.map(drop)
    }
}
