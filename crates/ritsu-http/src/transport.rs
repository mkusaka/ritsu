//! A buffered stream shared by both roles, and small future helpers.
use crate::Phase;
use crate::{proto::BodyDecoder, server::wait, server_input, BodyRate, Error};
use ritsu::{
    coop::{self, checkpoint, unconstrained, yield_now},
    io::{append_some, AsyncRead, AsyncWrite},
    time::{timeout, timeout_at},
};
use std::{
    future::Future,
    io::{self, IoSlice},
    pin::pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
    time::{Duration, Instant},
};

#[path = "transport_steps.rs"]
mod steps;
pub(crate) use steps::Look;
use steps::{look, BUFFER};
/// Memory that an idle connection keeps for each direction. Enough for most
/// requests, so that they need no new memory.
const IDLE: usize = 1024;
/// Largest body copied behind its head if the stream takes several buffers.
const SMALL: usize = 512;

/// Notes a wake during a poll of [`Transport::probe`] or [`attempt`].
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

/// Turns of the task that an attempt after its limit gets while it is interrupted.
const REPEATS: usize = 256;

/// As `timeout`, but a pending poll after the limit counts only if it did not
/// wake its own task. Otherwise it was interrupted or gave way, and says nothing
/// about the peer. A caller that was away can start with no time left.
///
/// Used for the HTTP/1.1 shutdown look, not to extend a time limit. WebSocket
/// session probes use the same rule; `timeout` gives at most one more turn.
pub(crate) async fn attempt<F: Future>(
    limit: Duration,
    make: impl FnOnce() -> F,
) -> Option<F::Output> {
    let mut future = pin!(make());
    if let Ok(output) = timeout(limit, future.as_mut()).await {
        return Some(output);
    }
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    for _ in 0..REPEATS {
        // Bound first, because the context may not live across the wait.
        let poll = coop::look(|| future.as_mut().poll(&mut Context::from_waker(&waker)));
        // The last look relies on the operation honoring the scope installed above.
        match look(poll, woken.0.swap(false, Ordering::AcqRel), true) {
            Look::Done(output) => return Some(output),
            Look::Empty(_) => return None,
            Look::Unknown => yield_now().await,
        }
    }
    None
}

/// One stream with its over-read input and its unsent output.
pub(crate) struct Transport<S> {
    stream: S,
    /// Received bytes. Those before the start are consumed.
    input: Vec<u8>,
    start: usize,
    pub out: Vec<u8>,
    /// Bytes of the output already sent.
    sent: usize,
    // Set while a message is being written. If that fails or is cancelled,
    // an unknown prefix is on the wire and nothing may follow it.
    broken: bool,
    /// Something was written after the last completed flush.
    unflushed: bool,
    pub pace: Pace,
}

/// How fast the peer takes the current message. Only for the server.
#[derive(Default)]
pub(crate) struct Pace {
    pub rate: Option<BodyRate>,
    sent: u64,
    blocked: Duration,
}
impl Pace {
    /// Start a new message.
    pub fn restart(&mut self) {
        self.sent = 0;
        self.blocked = Duration::ZERO;
    }

    /// Longest wait for the next progress.
    fn limit(&self, limit: Duration) -> Duration {
        wait::paced(
            limit,
            self.rate.map(|rate| rate.allowance(self.sent)),
            self.blocked,
        )
    }
}

/// Adds the time until it is dropped, also when an operation is cancelled.
pub(crate) struct Stopwatch<'a> {
    total: &'a mut Duration,
    start: Instant,
}
impl<'a> Stopwatch<'a> {
    pub fn start(total: &'a mut Duration) -> Self {
        let start = ritsu::time::now();
        Self { total, start }
    }
}
impl Drop for Stopwatch<'_> {
    fn drop(&mut self) {
        wait::charge(
            self.total,
            ritsu::time::now().saturating_duration_since(self.start),
        );
    }
}

impl<S: AsyncRead + AsyncWrite> Transport<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            input: Vec::new(),
            start: 0,
            out: Vec::new(),
            sent: 0,
            broken: false,
            unflushed: false,
            pace: Pace::default(),
        }
    }

    pub fn buffered(&self) -> &[u8] {
        steps::buffered(&self.input, self.start)
    }

    pub fn consume(&mut self, count: usize) {
        steps::consume(&mut self.start, count, self.input.len());
    }

    /// Give back the memory of a large message before a wait for the next one.
    pub fn relax(&mut self) {
        if self.buffered().is_empty() && self.input.capacity() > IDLE {
            self.input = Vec::new();
            self.start = 0;
        }
        if self.out.is_empty() && self.out.capacity() > IDLE {
            self.out = Vec::new();
        }
    }

    /// The stream and its over-read input.
    pub fn into_parts(mut self) -> (S, Vec<u8>) {
        self.input.drain(..self.start);
        (self.stream, self.input)
    }

    pub fn is_broken(&self) -> bool {
        self.broken
    }

    /// Read more input once the buffer is empty. Zero is the end of the
    /// stream. Cancellation loses nothing if the stream's own read does not.
    pub async fn fill(&mut self) -> io::Result<usize> {
        let limit = steps::refill(&mut self.start, &mut self.input);
        append_some(&mut self.stream, &mut self.input, limit).await
    }

    /// Look once for input without waiting. A read that gave no answer gets a second
    /// poll in the next turn, because one interruption should not cost a connection.
    /// A task of Tokio that had no budget left has some again by then.
    pub async fn probe(&mut self) -> Look<io::Result<usize>> {
        let mut fill = pin!(unconstrained(self.fill()));
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(woken.clone());
        let mut seen = Look::Unknown;
        for _ in 0..2 {
            // A wake that came late, after the poll before, says nothing about this one.
            woken.0.store(false, Ordering::Release);
            // Generic AsyncRead erases evidence; this path still relies on its marked-read contract.
            let poll = coop::look(|| fill.as_mut().poll(&mut Context::from_waker(&waker)));
            seen = look(poll, woken.0.load(Ordering::Acquire), true);
            if !matches!(seen, Look::Unknown) {
                break;
            }
            yield_now().await;
        }
        seen
    }

    /// Send the pending output. The limit applies to each partial write.
    /// Dropping the future breaks the stream.
    pub async fn flush(&mut self, limit: Duration) -> Result<(), Error> {
        self.send(&[], limit).await
    }

    /// Send the pending output followed by this data. Dropping the future
    /// breaks the stream.
    pub async fn send(&mut self, data: &[u8], limit: Duration) -> Result<(), Error> {
        if !steps::begin_send(&mut self.broken) {
            return Err(Error::InvalidState("an earlier write was interrupted"));
        }
        // Small data costs less to copy than to pass separately. Without a
        // vectored write, a separate part also costs another call.
        let rest = if data.is_empty() {
            data
        } else if data.len() <= SMALL || (data.len() <= BUFFER && !self.stream.is_write_vectored())
        {
            self.out.extend_from_slice(data);
            &[]
        } else {
            data
        };
        let mut sent = 0;
        while sent < rest.len() {
            self.unflushed = true;
            let head = &self.out[self.sent..];
            let parts = [IoSlice::new(head), IoSlice::new(&rest[sent..])];
            let count = write_once(&mut self.stream, &mut self.pace, &parts, limit).await?;
            sent += steps::advance(&mut self.sent, head.len(), count);
        }
        let result = self.resume(limit).await;
        steps::end_send(&mut self.broken, result)
    }

    /// Send the pending output. After dropping the future, any later write
    /// continues where this one stopped. Only a failure breaks the stream.
    pub async fn resume(&mut self, limit: Duration) -> Result<(), Error> {
        while self.sent < self.out.len() {
            self.unflushed = true;
            let unsent = [IoSlice::new(&self.out[self.sent..])];
            match write_once(&mut self.stream, &mut self.pace, &unsent, limit).await {
                Ok(count) => {
                    steps::advance(&mut self.sent, count, count);
                }
                Err(error) => {
                    self.broken = true;
                    return Err(error);
                }
            }
        }
        steps::sent_all(&mut self.sent, &mut self.out);
        // Do not keep an allocation inflated by one large message.
        self.out.shrink_to(4 * BUFFER);
        // The peer may be waiting for 100 Continue before it sends any body.
        if self.unflushed {
            let limit = self.pace.limit(limit);
            let start = ritsu::time::now();
            let flushed = timeout_at(start.checked_add(limit), self.flush_stream()).await;
            let elapsed = ritsu::time::now().saturating_duration_since(start);
            wait::charge(&mut self.pace.blocked, elapsed);
            steps::after_flush(&mut self.broken, matches!(flushed, Ok(Ok(()))));
            flushed.map_err(|_| Error::Timeout(Phase::Write))??;
        }
        Ok(())
    }

    /// Write a prefix without the rules for a broken stream. The caller
    /// keeps track of progress.
    pub async fn write_some(&mut self, data: &[u8]) -> io::Result<usize> {
        self.unflushed = true;
        self.stream.write(data).await
    }

    pub fn is_unflushed(&self) -> bool {
        self.unflushed
    }

    /// Give up on the output after a failure.
    pub fn forget_flush(&mut self) {
        self.unflushed = false;
    }

    /// Try once to flush the stream, for callers that count interruptions.
    pub async fn flush_once(&mut self) -> io::Result<()> {
        self.stream.flush().await?;
        self.unflushed = false;
        Ok(())
    }

    /// Flush the stream itself. Repeat it after dropping the future.
    pub async fn flush_stream(&mut self) -> io::Result<()> {
        loop {
            match self.stream.flush().await {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => checkpoint().await,
                result => {
                    result?;
                    self.unflushed = false;
                    return Ok(());
                }
            }
        }
    }

    /// Announce the end of the output. Returns false if the stream cannot,
    /// and an error if the peer is gone or does not accept the output.
    pub async fn close_write(&mut self, limit: Duration) -> Result<bool, Error> {
        match timeout(limit, self.stream.close_write()).await {
            Err(_) => Err(Error::Timeout(Phase::Write)),
            Ok(Err(e)) if e.kind() == io::ErrorKind::Unsupported => Ok(false),
            Ok(result) => {
                result?;
                Ok(true)
            }
        }
    }

    /// Discard input until the end of the stream or this limit.
    pub async fn discard_input(&mut self, limit: Duration) {
        let _ = timeout(limit, async {
            loop {
                self.consume(self.buffered().len());
                if !matches!(self.fill().await, Ok(1..)) {
                    return;
                }
            }
        })
        .await;
    }

    /// Decode from buffered input only. None means more input is needed.
    /// Zero bytes in a nonempty destination means the end of the body.
    pub fn take_body(
        &mut self,
        body: &mut BodyDecoder,
        dst: &mut [u8],
    ) -> Result<Option<usize>, Error> {
        Ok(server_input::take(body, &self.input, &mut self.start, dst)?)
    }

    pub fn drain_body(
        &mut self,
        body: &mut BodyDecoder,
        left: &mut u64,
    ) -> Result<Option<bool>, Error> {
        Ok(server_input::drain_buffer(
            body,
            &self.input,
            &mut self.start,
            left,
        )?)
    }

    /// Read a piece of the body. The limit applies to the whole call, so
    /// input that completes no piece cannot extend it.
    pub async fn read_body(
        &mut self,
        body: &mut BodyDecoder,
        dst: &mut [u8],
        limit: Duration,
    ) -> Result<usize, Error> {
        let read = async {
            loop {
                if let Some(count) = self.take_body(body, dst)? {
                    return Ok(count);
                }
                if self.fill().await? == 0 && !body.end_input() {
                    return Err(Error::UnexpectedEof);
                }
            }
        };
        timeout(limit, read)
            .await
            .unwrap_or(Err(Error::Timeout(Phase::Body)))
    }
}

async fn write_once<S: AsyncWrite>(
    stream: &mut S,
    pace: &mut Pace,
    parts: &[IoSlice<'_>],
    mut limit: Duration,
) -> Result<usize, Error> {
    checkpoint().await;
    // An interruption is not progress. Count from the time blocked so far, so
    // that a retry has only what is left. A stored deadline would add to the
    // memory of every connection.
    limit = limit.saturating_add(pace.blocked);
    loop {
        // The result must be gone before the wait below, for the same reason.
        {
            // Do not retain the remaining rate allowance across the write poll.
            let left = {
                let allowance = pace.limit(Duration::MAX);
                if allowance.is_zero() && !pace.blocked.is_zero() {
                    return Err(Error::Timeout(Phase::Write));
                }
                allowance.min(limit.saturating_sub(pace.blocked))
            };
            let written = {
                let clock = Stopwatch::start(&mut pace.blocked);
                // Use the same start for the deadline and for the blocked-time charge.
                timeout_at(clock.start.checked_add(left), stream.write_vectored(parts)).await
            };
            match written {
                Err(_) => return Err(Error::Timeout(Phase::Write)),
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                Ok(Err(e)) => return Err(e.into()),
                Ok(Ok(0)) => return Err(io::Error::from(io::ErrorKind::WriteZero).into()),
                Ok(Ok(count)) if count > parts.iter().map(|part| part.len()).sum() => {
                    return Err(io::Error::from(io::ErrorKind::InvalidData).into());
                }
                Ok(Ok(count)) => {
                    pace.sent = crate::server_steps::credit(pace.sent, count as u64);
                    return Ok(count);
                }
            }
        }
        {
            let _clock = Stopwatch::start(&mut pace.blocked);
            checkpoint().await;
        }
        if pace.limit(limit.saturating_sub(pace.blocked)).is_zero() {
            return Err(Error::Timeout(Phase::Write));
        }
    }
}

#[cfg(unix)]
#[test]
fn idle_buffers_keep_at_most_one_kib_but_never_discard_a_suffix() {
    let (stream, _peer) = ritsu::io::UnixStream::pair().unwrap();
    let mut io = Transport::new(stream);
    assert_eq!(BUFFER, 8 * 1024);
    io.input = Vec::with_capacity(1024);
    io.out = Vec::with_capacity(1024);
    io.relax();
    assert_eq!((io.input.capacity(), io.out.capacity()), (1024, 1024));
    io.input.resize(1025, b'x');
    io.consume(1024);
    io.out.reserve(1025);
    io.relax();
    assert_eq!(io.buffered(), b"x");
    assert_eq!(io.out.capacity(), 0);
    io.consume(1);
    io.relax();
    assert_eq!(io.input.capacity(), 0);
}

#[test]
fn idle_probe_forwards_the_mark_past_a_cached_miss() {
    struct CachedMiss;
    impl AsyncRead for CachedMiss {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            if !ritsu::internal::budget::looks() {
                std::future::pending().await // The ordinary path never observes the byte.
            } else {
                dst[0] = b'x';
                Ok(1)
            }
        }
    }
    impl AsyncWrite for CachedMiss {
        async fn write<'a>(&'a mut self, _: &'a [u8]) -> io::Result<usize> {
            panic!("an idle probe must not write")
        }
    }
    let mut transport = Transport::new(CachedMiss);
    let result = ritsu::LocalExecutor::new().run_until(transport.probe());
    assert!(matches!(result, Look::Done(Ok(1))));
    assert_eq!(transport.buffered(), b"x");
}

#[test]
fn rate_credit_does_not_wrap_after_a_long_stream() {
    struct Sink;
    impl AsyncWrite for Sink {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            Ok(src.len())
        }
    }
    let mut pace = Pace {
        sent: u64::MAX,
        ..Pace::default()
    };
    ritsu::LocalExecutor::new()
        .run_until(write_once(
            &mut Sink,
            &mut pace,
            &[IoSlice::new(b"a")],
            Duration::from_secs(1),
        ))
        .unwrap();
    assert_eq!(pace.sent, u64::MAX);

    pace.rate = Some(BodyRate {
        bytes_per_second: 1,
        grace: Duration::from_secs(1),
    });
    pace.sent = 0;
    pace.blocked = Duration::from_secs(2);
    let result = ritsu::LocalExecutor::new().run_until(write_once(
        &mut Sink,
        &mut pace,
        &[IoSlice::new(b"a")],
        Duration::from_secs(1),
    ));
    assert!(matches!(result, Err(Error::Timeout(Phase::Write))));
}

mod futures;
pub(crate) use futures::{guarded, guarded_inline, now};
