//! A buffered stream shared by both roles, and small future helpers.
use crate::{
    proto::{BodyDecoder, BodyEvent},
    BodyRate, Error,
};
use ritsu::{
    coop::{checkpoint, unconstrained},
    io::{timeout, AsyncRead, AsyncWrite},
};
use std::{
    future::{poll_fn, Future},
    io::{self, IoSlice},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::pin,
    task::Poll,
    time::{Duration, Instant},
};

/// Bytes read at once, and the largest body copied behind its head.
const BUFFER: usize = 8 * 1024;
/// Memory that an idle connection keeps for each direction. Enough for most
/// requests, so that they need no new memory.
const IDLE: usize = 1024;
/// Largest body copied behind its head if the stream takes several buffers.
const SMALL: usize = 512;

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
        match self.rate {
            Some(rate) => limit.min(rate.allowance(self.sent).saturating_sub(self.blocked)),
            None => limit,
        }
    }
}

/// Adds the time until it is dropped, also when an operation is cancelled.
pub(crate) struct Stopwatch<'a> {
    total: &'a mut Duration,
    start: Instant,
}
impl<'a> Stopwatch<'a> {
    pub fn start(total: &'a mut Duration) -> Self {
        let start = Instant::now();
        Self { total, start }
    }
}
impl Drop for Stopwatch<'_> {
    fn drop(&mut self) {
        *self.total = self.total.saturating_add(self.start.elapsed());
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
        &self.input[self.start..]
    }

    pub fn consume(&mut self, count: usize) {
        self.start += count;
        debug_assert!(self.start <= self.input.len());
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
        debug_assert!(self.buffered().is_empty());
        self.start = 0;
        self.input.clear();
        loop {
            checkpoint().await;
            match self.stream.read_append(&mut self.input, BUFFER).await {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                result => return result,
            }
        }
    }

    /// Send the pending output. The limit applies to each partial write.
    /// Dropping the future breaks the stream.
    pub async fn flush(&mut self, limit: Duration) -> Result<(), Error> {
        self.send(&[], limit).await
    }

    /// Send the pending output followed by this data. Dropping the future
    /// breaks the stream.
    pub async fn send(&mut self, data: &[u8], limit: Duration) -> Result<(), Error> {
        if self.broken {
            return Err(Error::InvalidState("an earlier write was interrupted"));
        }
        // Small data costs less to copy than to pass separately. Without a
        // vectored write, a separate part also costs another call.
        let most = if self.stream.is_write_vectored() {
            SMALL
        } else {
            BUFFER
        };
        let rest = if data.len() <= most {
            self.out.extend_from_slice(data);
            &[]
        } else {
            data
        };
        self.broken = true;
        let mut sent = 0;
        while sent < rest.len() {
            self.unflushed = true;
            let head = &self.out[self.sent..];
            let parts = [IoSlice::new(head), IoSlice::new(&rest[sent..])];
            let count = write_once(&mut self.stream, &mut self.pace, &parts, limit).await?;
            let of_head = count.min(head.len());
            self.sent += of_head;
            sent += count - of_head;
        }
        self.resume(limit).await?;
        if self.unflushed {
            let limit = self.pace.limit(limit);
            let start = Instant::now();
            let flushed = timeout(limit, self.flush_stream()).await;
            self.pace.blocked = self.pace.blocked.saturating_add(start.elapsed());
            flushed.map_err(|_| Error::Timeout("write"))??;
        }
        self.broken = false;
        Ok(())
    }

    /// Send the pending output. After dropping the future, any later write
    /// continues where this one stopped. Only a failure breaks the stream.
    pub async fn resume(&mut self, limit: Duration) -> Result<(), Error> {
        while self.sent < self.out.len() {
            self.unflushed = true;
            let unsent = [IoSlice::new(&self.out[self.sent..])];
            match write_once(&mut self.stream, &mut self.pace, &unsent, limit).await {
                Ok(count) => self.sent += count,
                Err(error) => {
                    self.broken = true;
                    return Err(error);
                }
            }
        }
        self.out.clear();
        self.sent = 0;
        // Do not keep an allocation inflated by one large message.
        self.out.shrink_to(4 * BUFFER);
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
            Err(_) => Err(Error::Timeout("write")),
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
        let (used, event) = body.decode(&self.input[self.start..], dst.len())?;
        let result = match event {
            BodyEvent::Data(data) => {
                dst[..data.len()].copy_from_slice(data);
                Some(data.len())
            }
            BodyEvent::End => Some(0),
            BodyEvent::NeedInput => None,
        };
        self.consume(used);
        Ok(result)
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
            .unwrap_or(Err(Error::Timeout("body")))
    }
}

async fn write_once<S: AsyncWrite>(
    stream: &mut S,
    pace: &mut Pace,
    parts: &[IoSlice<'_>],
    limit: Duration,
) -> Result<usize, Error> {
    loop {
        checkpoint().await;
        let limit = pace.limit(limit);
        let written = {
            let _clock = Stopwatch::start(&mut pace.blocked);
            timeout(limit, stream.write_vectored(parts)).await
        };
        return match written {
            Err(_) => Err(Error::Timeout("write")),
            Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
            Ok(Err(e)) => Err(e.into()),
            Ok(Ok(0)) => Err(io::Error::from(io::ErrorKind::WriteZero).into()),
            Ok(Ok(count)) if count > parts.iter().map(|part| part.len()).sum() => {
                Err(io::Error::from(io::ErrorKind::InvalidData).into())
            }
            Ok(Ok(count)) => {
                pace.sent += count as u64;
                Ok(count)
            }
        };
    }
}

/// Poll a future once and drop it. None means that it cannot proceed, not
/// that the poll budget is spent. Made here, because an async function stores
/// an argument in addition to the place where it is polled.
pub(crate) async fn now<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    let mut future = pin!(unconstrained(make()));
    poll_fn(|cx| {
        Poll::Ready(match future.as_mut().poll(cx) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        })
    })
    .await
}

/// Run a future to completion and destroy it. None reports a panic.
pub(crate) async fn guarded<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    let mut future = Box::pin(make());
    let output = poll_fn(
        |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(poll) => poll.map(Some),
            Err(payload) => {
                discard(payload);
                Poll::Ready(None)
            }
        },
    )
    .await;
    discard(future);
    output
}

/// Drop a value whose destructor may panic, even with a hostile payload.
fn discard<T>(value: T) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        std::mem::forget(payload);
    }
}
