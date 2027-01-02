//! Ciphertext transport. Independent of the TLS state machine.
use crate::stream::window::{Input, Window, INPUT};
use ritsu::{
    coop::unconstrained,
    io::{poll_read_some, read_some, AsyncRead, AsyncWrite, PollRead, PollState, Transfer},
};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    task::{ready, Context, Poll, Waker},
};

/// Unprocessed input and its source.
pub(crate) struct Receiver<R> {
    io: R,
    input: Vec<u8>,
    window: Window,
}

impl<R: PollRead> Input<io::Error> for (&mut R, &mut PollState, &mut Context<'_>) {
    fn read(&mut self, bytes: &mut [u8]) -> Poll<io::Result<usize>> {
        poll_read_some(self.0, self.1, self.2, bytes)
    }
}

impl<R: AsyncRead> Receiver<R> {
    pub(crate) fn new(io: R) -> Self {
        Self {
            io,
            input: vec![0; INPUT],
            window: Window { start: 0, end: 0 },
        }
    }

    pub(crate) fn get_ref(&self) -> &R {
        &self.io
    }

    pub(crate) fn into_inner(self) -> R {
        self.io
    }

    /// Read once if there is no unprocessed input. Progress is recorded in
    /// the same poll in which the stream reports it.
    pub(crate) fn fill(&mut self) -> impl Future<Output = io::Result<()>> + '_ {
        self.window
            .fill_window(read_some(&mut self.io, &mut self.input))
    }

    /// As [`Self::fill`], with the wait in `state`.
    pub(crate) fn poll_fill(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>>
    where
        R: PollRead,
    {
        self.window
            .poll_fill(&mut (&mut self.io, state, cx), &mut self.input)
    }

    /// Empty after a fill means EOF.
    pub(crate) fn input(&self) -> &[u8] {
        self.window.input(&self.input)
    }

    pub(crate) fn consume(&mut self, count: usize) {
        self.window.consume(count);
        if self.input.len() < INPUT {
            self.resize(false);
        }
    }

    pub(crate) fn relax(&mut self) {
        if self.input.len() == INPUT {
            self.resize(true);
        }
    }

    pub(crate) fn resize(&mut self, publishing: bool) {
        if let Some(len) = self.window.replacement(self.input.len(), publishing) {
            self.input = vec![0; len];
        }
    }
}

#[test]
fn idle_receiver_releases_only_an_empty_window() {
    struct NoRead;
    impl AsyncRead for NoRead {
        async fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            unreachable!()
        }
    }

    let mut r = Receiver::new(NoRead);
    r.input[0] = 42;
    r.window.refill(1);
    r.relax();
    assert_eq!(r.input(), [42]);
    assert_eq!(r.input.len(), INPUT);
    r.consume(1);
    r.relax();
    assert_eq!(r.input.len(), 256);
    let ptr = r.input.as_ptr();
    r.relax();
    assert_eq!(r.input.as_ptr(), ptr);
    r.window.refill(256);
    r.consume(255);
    assert_eq!(r.input.len(), 256);
    r.consume(1);
    assert_eq!(r.input.len(), INPUT);
    assert!(r.input().is_empty());
}

pub(crate) enum Task {
    Records,
    Flush,
    Close,
}

#[path = "stream/transfer_slot.rs"]
mod transfer_slot;
use transfer_slot::{Done, Operation, Slot};

type SendFuture<W> = Pin<Box<dyn Future<Output = Done<W, io::Error>> + Send>>;

impl<W, F: Future<Output = Done<W, io::Error>> + ?Sized> Operation<W, io::Error, &mut Context<'_>>
    for Pin<Box<F>>
{
    fn progress(&mut self, context: &mut Context<'_>) -> Poll<Done<W, io::Error>> {
        self.as_mut().poll(context)
    }
}

/// Own the writer and the bytes for the whole operation. A write that made
/// unreported progress before suspending can then always be resumed.
async fn perform<W: AsyncWrite>(mut io: W, buffer: Vec<u8>, task: Task) -> Done<W, io::Error> {
    let result = match task {
        Task::Records => Transfer::new(&buffer[..]).write_all(&mut io).await,
        Task::Flush => io.flush().await,
        Task::Close => match io.close_write().await {
            // The peer has close_notify, which already ends the data.
            Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(()),
            result => result,
        },
    };
    Done { io, buffer, result }
}

#[path = "stream/wakers.rs"]
mod wakers;
pub(crate) use wakers::Side;
pub(crate) use wakers::Wakers;

#[path = "stream/fault.rs"]
mod fault;
use fault::Fault;

impl fault::Error<io::ErrorKind> for io::Error {
    fn kind(&self) -> io::ErrorKind {
        io::Error::kind(self)
    }

    fn from_kind(k: io::ErrorKind) -> Self {
        k.into()
    }
}

/// The writer and at most one operation in progress.
pub(crate) struct Sender<W> {
    slot: Slot<W, SendFuture<W>>,
    /// Output for the next send. Keeps its allocation.
    pub(crate) buffer: Vec<u8>,
    fault: Option<Fault<io::Error, io::ErrorKind>>,
    pub(crate) wakers: Arc<Wakers>,
    unflushed: bool,
    closed: bool,
}

impl<W: AsyncWrite + 'static> Sender<W> {
    pub(crate) fn new(io: W) -> Self {
        Self {
            slot: Slot::Idle(io),
            buffer: Vec::new(),
            fault: None,
            wakers: Arc::default(),
            unflushed: false,
            closed: false,
        }
    }

    /// The operation in progress wants to be polled.
    pub(crate) fn is_woken(&self) -> bool {
        self.wakers.is_woken()
    }

    /// Finish the operation in progress, if any. A failure is kept for
    /// [`Self::check`].
    pub(crate) fn poll_idle(&mut self, cx: &mut Context<'_>, side: Side) -> Poll<()> {
        if matches!(self.slot, Slot::Busy(_)) {
            self.wakers.register(side, cx.waker());
            let waker = Waker::from(self.wakers.clone());
            // A future that unwound cannot be resumed by the other half.
            let poll = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                transfer_slot::advance(&mut self.slot, &mut Context::from_waker(&waker))
            }));
            let (mut buffer, result) = match poll {
                Ok(result) => ready!(result),
                Err(payload) => {
                    self.slot = Slot::Vacant;
                    self.fault = Some(Fault::Reported(io::ErrorKind::BrokenPipe));
                    self.wakers.finish(side);
                    std::panic::resume_unwind(payload);
                }
            };
            buffer.clear();
            self.buffer = buffer;
            fault::record(&mut self.fault, result);
            self.wakers.finish(side);
        }
        Poll::Ready(())
    }

    /// The writer, unless it is in use.
    pub(crate) fn into_inner(self) -> Option<W> {
        match self.slot {
            Slot::Idle(io) => Some(io),
            _ => None,
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        matches!(self.slot, Slot::Idle(_))
    }

    /// The write direction has ended, so nothing more can be sent.
    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }

    pub(crate) fn failed(&self) -> bool {
        self.fault.is_some()
    }

    /// A failed send may have torn a record, so the failure is permanent.
    /// The original error is returned once and its kind afterwards.
    pub(crate) fn check(&mut self) -> io::Result<()> {
        fault::check(&mut self.fault)
    }

    /// Begin an operation. The sender must be idle. Poll it to make progress.
    pub(crate) fn start(&mut self, task: Task) {
        match std::mem::replace(&mut self.slot, Slot::Vacant) {
            Slot::Idle(io) => {
                self.unflushed = matches!(task, Task::Records);
                let buffer = std::mem::take(&mut self.buffer);
                // A used up budget must not hold back records that the writer
                // has room for. One batch bounds the work.
                self.slot = Slot::Busy(Box::pin(unconstrained(perform(io, buffer, task))));
            }
            other => {
                debug_assert!(false, "an operation is in progress");
                self.slot = other;
            }
        }
    }

    /// Flush the writer if records were sent since the last time.
    pub(crate) fn poll_flush(&mut self, cx: &mut Context<'_>, side: Side) -> Poll<io::Result<()>> {
        ready!(self.poll_idle(cx, side));
        self.check()?;
        if self.unflushed {
            self.start(Task::Flush);
            ready!(self.poll_idle(cx, side));
            self.check()?;
        }
        Poll::Ready(Ok(()))
    }

    /// End the direction once. The writer must be flushed.
    pub(crate) fn poll_close(&mut self, cx: &mut Context<'_>, side: Side) -> Poll<io::Result<()>> {
        if !self.closed {
            self.closed = true;
            self.start(Task::Close);
        }
        ready!(self.poll_idle(cx, side));
        Poll::Ready(self.check())
    }
}
