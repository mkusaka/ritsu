//! Ciphertext transport. Independent of the TLS state machine.
use ritsu::{
    coop::unconstrained,
    io::{read_some, AsyncRead, AsyncWrite, PollRead, PollState, Transfer},
};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    task::{ready, Context, Poll, Wake, Waker},
};

/// Room for one record of maximum size with its header and expansion.
const INPUT: usize = 18 * 1024;

/// Unprocessed input and its source.
pub(crate) struct Receiver<R> {
    io: R,
    input: Vec<u8>,
    start: usize,
    end: usize,
}

impl<R: AsyncRead> Receiver<R> {
    pub(crate) fn new(io: R) -> Self {
        Self {
            io,
            input: vec![0; INPUT],
            start: 0,
            end: 0,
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
    pub(crate) async fn fill(&mut self) -> io::Result<()> {
        if self.start < self.end {
            return Ok(());
        }
        self.end = read_some(&mut self.io, &mut self.input).await?;
        self.start = 0;
        Ok(())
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
        if self.start == self.end {
            self.end = ready!(self.io.poll_read(state, cx, &mut self.input))?;
            self.start = 0;
        }
        Poll::Ready(Ok(()))
    }

    /// Empty after a fill means EOF.
    pub(crate) fn input(&self) -> &[u8] {
        &self.input[self.start..self.end]
    }

    pub(crate) fn consume(&mut self, count: usize) {
        self.start = self.end.min(self.start + count);
    }
}

pub(crate) enum Task {
    Records,
    Flush,
    Close,
}

struct Done<W> {
    io: W,
    buffer: Vec<u8>,
    result: io::Result<()>,
}

/// Own the writer and the bytes for the whole operation. A write that made
/// unreported progress before suspending can then always be resumed.
async fn perform<W: AsyncWrite>(mut io: W, buffer: Vec<u8>, task: Task) -> Done<W> {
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

/// Which half polls. Both may wait for the same send.
#[derive(Clone, Copy)]
pub(crate) enum Side {
    Read,
    Write,
}

/// The wakers of both halves. Waking one half is not enough, since it may
/// have stopped polling.
#[derive(Default)]
struct Wakers {
    sides: Mutex<[Option<Waker>; 2]>,
    /// The operation was woken since it was last polled.
    woken: AtomicBool,
}

impl Wakers {
    fn register(&self, side: Side, waker: &Waker) {
        let waker = waker.clone();
        let old = self.sides.lock().unwrap()[side as usize].replace(waker);
        drop(old);
    }
    /// The operation is over. This side is running and needs no waker, but
    /// the other one may wait for it too.
    fn finish(&self, side: Side) {
        let own = self.sides.lock().unwrap()[side as usize].take();
        drop(own);
        self.wake_all();
    }
    fn wake_all(&self) {
        let wakers = std::mem::take(&mut *self.sides.lock().unwrap());
        wakers.into_iter().flatten().for_each(Waker::wake);
    }
}

impl Wake for Wakers {
    fn wake(self: Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        self.wake_all();
    }
}

enum Slot<W> {
    Idle(W),
    Busy(Pin<Box<dyn Future<Output = Done<W>> + Send>>),
    /// Only while moving between the other two states.
    Moving,
}

enum Fault {
    Fresh(io::Error),
    Reported(io::ErrorKind),
}

/// The writer and at most one operation in progress.
pub(crate) struct Sender<W> {
    slot: Slot<W>,
    /// Output for the next send. Keeps its allocation.
    pub(crate) buffer: Vec<u8>,
    fault: Option<Fault>,
    wakers: Arc<Wakers>,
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

    /// Make every waiting half check its condition again.
    pub(crate) fn wake_all(&self) {
        self.wakers.wake_all();
    }

    /// The operation in progress wants to be polled.
    pub(crate) fn is_woken(&self) -> bool {
        self.wakers.woken.load(Ordering::Acquire)
    }

    /// Finish the operation in progress, if any. A failure is kept for
    /// [`Self::check`].
    pub(crate) fn poll_idle(&mut self, cx: &mut Context<'_>, side: Side) -> Poll<()> {
        if let Slot::Busy(operation) = &mut self.slot {
            self.wakers.register(side, cx.waker());
            self.wakers.woken.store(false, Ordering::Release);
            let waker = Waker::from(self.wakers.clone());
            let mut done = ready!(operation.as_mut().poll(&mut Context::from_waker(&waker)));
            self.slot = Slot::Idle(done.io);
            done.buffer.clear();
            self.buffer = done.buffer;
            if let Err(error) = done.result {
                self.fault = Some(Fault::Fresh(error));
            }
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
        match self.fault.take() {
            None => Ok(()),
            Some(Fault::Fresh(error)) => {
                self.fault = Some(Fault::Reported(error.kind()));
                Err(error)
            }
            Some(Fault::Reported(kind)) => {
                self.fault = Some(Fault::Reported(kind));
                Err(kind.into())
            }
        }
    }

    /// Begin an operation. The sender must be idle. Poll it to make progress.
    pub(crate) fn start(&mut self, task: Task) {
        match std::mem::replace(&mut self.slot, Slot::Moving) {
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
