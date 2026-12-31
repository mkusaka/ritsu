//! Sending a request while receiving its response on one unsplit stream.
#[path = "upload_steps.rs"]
mod steps;
use crate::{
    body::{Body, Content, Source},
    proto::{encode_chunk, encode_last_chunk, Headers},
    transport::{attempt, now, Transport},
    Error,
};
use ritsu::{
    coop::{checkpoint, yield_now},
    future::{either, Either},
    io::{AsyncRead, AsyncWrite},
    stream,
    time::timeout,
};
use std::{
    collections::VecDeque,
    future::poll_fn,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

/// First and longest time to wait in one direction before trying the other.
const SLICE: Duration = Duration::from_millis(2);
const MAX_SLICE: Duration = Duration::from_millis(64);

/// The unsent part of a request.
#[derive(Default)]
pub(crate) struct Upload {
    queue: VecDeque<Arc<Vec<u8>>>,
    /// Bytes of the first piece already sent.
    sent: usize,
    source: Option<Source>,
    /// Bytes still owed by a source of known length.
    left: Option<u64>,
    /// The stream refused a write, so the rest was discarded.
    failure: Option<io::Error>,
    /// When the request was flushed or the remaining output was discarded.
    ended: Option<Instant>,
}

impl Upload {
    pub fn new(head: Vec<u8>, body: Body) -> Self {
        let mut upload = Self::default();
        let bytes = match body.0 {
            Content::Bytes(bytes) => Some(bytes),
            Content::Stream { source, length } => {
                upload.source = Some(source);
                upload.left = length;
                None
            }
        };
        steps::start(&mut upload.queue, head, bytes);
        upload
    }

    /// Nothing more will be written.
    fn is_over(&self) -> bool {
        self.queue.is_empty() && self.source.is_none()
    }

    /// The whole request is on the stream.
    pub fn is_complete(&self) -> bool {
        self.is_over() && self.failure.is_none()
    }

    /// Later calls report the same kind of failure.
    pub fn take_failure(&mut self) -> Option<io::Error> {
        let failure = self.failure.as_mut()?;
        let kind = failure.kind();
        Some(std::mem::replace(failure, kind.into()))
    }

    /// Time since the end of the request, zero while it is being sent.
    pub fn since_end(&self) -> Duration {
        self.ended.map_or(Duration::ZERO, |ended| ended.elapsed())
    }

    fn settle(&mut self, written: io::Result<usize>) {
        match written {
            Ok(count) if steps::accept(&mut self.queue, &mut self.sent, count) => {}
            other => {
                let error = match other {
                    Ok(0) => io::ErrorKind::WriteZero.into(),
                    Ok(_) => io::ErrorKind::InvalidData.into(),
                    Err(error) => error,
                };
                *self = Self {
                    failure: Some(error),
                    ..Self::default()
                };
            }
        }
        if self.failure.is_some() {
            self.ended = Some(Instant::now());
        }
    }

    /// A server can answer once a body of known length is complete, before
    /// the source has been asked for its end. Ask without waiting.
    pub async fn check_end(&mut self) -> Result<(), Error> {
        while self.queue.is_empty() && self.left == Some(0) {
            let Some(source) = &mut self.source else {
                break;
            };
            match now(|| poll_fn(|cx| source.as_mut().poll_next(cx))).await {
                Some(piece) => self.accept(piece)?,
                None => break,
            }
            checkpoint().await;
        }
        Ok(())
    }

    /// Queue the next piece of the source, or the end of the body. After a
    /// failure, asking the source again must not complete a damaged body.
    fn accept(&mut self, piece: Option<Result<Vec<u8>, Error>>) -> Result<(), Error> {
        let result = self.queue_next(piece);
        if result.is_err() {
            let failed = || Err(Error::InvalidState("the request body has failed"));
            self.source = Some(Box::pin(stream::iter(std::iter::repeat_with(failed))));
        }
        result
    }

    fn queue_next(&mut self, piece: Option<Result<Vec<u8>, Error>>) -> Result<(), Error> {
        let mut out = Vec::new();
        match (piece.transpose()?, &mut self.left) {
            (Some(piece), None) => encode_chunk(&mut out, &piece),
            (Some(piece), Some(left)) => {
                *left = left
                    .checked_sub(piece.len() as u64)
                    .ok_or(Error::InvalidState("the body exceeds its length"))?;
                out = piece;
            }
            (None, Some(1..)) => {
                return Err(Error::InvalidState("the body is shorter than its length"));
            }
            (None, left) => {
                if left.is_none() {
                    encode_last_chunk(&mut out, &Headers::new())?;
                }
                self.source = None;
            }
        }
        if !out.is_empty() {
            self.queue.push_back(Arc::new(out));
        } else if self.is_over() {
            self.ended = Some(Instant::now());
        }
        Ok(())
    }
}

/// An interrupted call moved nothing, so it must not extend a limit.
fn moved_on(written: &io::Result<usize>) -> bool {
    !matches!(written, Err(error) if error.kind() == io::ErrorKind::Interrupted)
}

/// Which limit applies once the request has been sent.
#[derive(Clone, Copy)]
pub(crate) enum Wait {
    /// Send the rest of the request without reading past the response.
    Sent,
    /// Input within this time of the end of the request.
    Head(Duration),
    /// Input within this time of a common start or, if later, the end of
    /// the request.
    Body(Duration, Instant),
}

/// Write some of this data, or flush without any.
async fn push<S: AsyncRead + AsyncWrite>(
    io: &mut Transport<S>,
    data: Option<&[u8]>,
) -> io::Result<usize> {
    match data {
        Some(data) => io.write_some(data).await,
        None => io.flush_once().await.map(|()| 0),
    }
}

/// Push again after each interruption, so that one is pending and not a result.
async fn push_through<S: AsyncRead + AsyncWrite>(
    io: &mut Transport<S>,
    data: Option<&[u8]>,
) -> io::Result<usize> {
    loop {
        let written = push(io, data).await;
        if moved_on(&written) {
            return written;
        }
        yield_now().await;
    }
}

/// Continue sending until some input arrives, and return its length. Zero is
/// the end of the stream. The input buffer must be empty.
///
/// Both directions borrow the whole stream, so only one can wait at a time.
/// Each is first tried once without waiting. If neither can proceed, wait
/// in the direction that moved last, for a short time that doubles while
/// nothing happens. A stall caused by the peer waiting for the other
/// direction thus ends within one slice.
///
/// This drops pending reads and writes and repeats them later. The stream
/// must therefore neither lose input in a dropped read nor accept bytes in a
/// dropped write. It must also deliver input while output is blocked.
pub(crate) async fn receive<S: AsyncRead + AsyncWrite>(
    io: &mut Transport<S>,
    upload: &mut Upload,
    reading: &mut bool,
    wait: Wait,
    write_timeout: Duration,
) -> Result<Option<usize>, Error> {
    // A peer can finish its output while it continues to read our request.
    let read = !matches!(wait, Wait::Sent);
    let mut moved = Instant::now();
    let mut slice = SLICE;
    loop {
        checkpoint().await;
        let front = steps::front(&upload.queue);
        let settled = front.is_none() && !io.is_unflushed();
        if settled && upload.source.is_none() {
            let (limit, what) = match wait {
                Wait::Sent => return Ok(None),
                Wait::Head(limit) => (limit.saturating_sub(upload.since_end()), "response head"),
                Wait::Body(limit, start) => {
                    let spent = start.elapsed().min(upload.since_end());
                    (limit.saturating_sub(spent), "body")
                }
            };
            let filled = attempt(limit, || io.fill()).await;
            return Ok(Some(filled.ok_or(Error::Timeout(what))??));
        }
        if let Some(source) = upload.source.as_mut().filter(|_| settled) {
            // Only the application delays the request now, so no limit applies.
            let next = poll_fn(|cx| source.as_mut().poll_next(cx));
            let piece = if read {
                match either(io.fill(), next).await {
                    Either::Left(filled) => return Ok(Some(filled?)),
                    Either::Right(piece) => piece,
                }
            } else {
                next.await
            };
            upload.accept(piece)?;
            moved = Instant::now();
            continue;
        }
        // Without queued data, the stream still has to be flushed.
        let data = front
            .as_deref()
            .map(|piece| steps::offer(piece, upload.sent));
        let mut written = now(|| push(io, data)).await.filter(moved_on);
        if written.is_none() {
            if read {
                if let Some(filled) = now(|| io.fill()).await {
                    *reading = true;
                    return Ok(Some(filled?));
                }
            }
            let left = write_timeout.saturating_sub(moved.elapsed());
            let hold = slice.min(left);
            slice = (slice * 2).min(MAX_SLICE);
            if left.is_zero() {
                // The looks above may have been interrupted.
                written = attempt(left, || push_through(io, data)).await;
                if written.is_none() {
                    if read {
                        if let Some(filled) = attempt(left, || io.fill()).await {
                            *reading = true;
                            return Ok(Some(filled?));
                        }
                    }
                    return Err(Error::Timeout("write"));
                }
            } else if read && *reading {
                if let Ok(filled) = timeout(hold, io.fill()).await {
                    return Ok(Some(filled?));
                }
            } else {
                let pushed = timeout(hold, push(io, data)).await;
                written = pushed.ok().filter(moved_on);
            }
        }
        if let Some(written) = written {
            match written {
                Ok(_) if data.is_none() => {
                    if upload.is_over() {
                        upload.ended = Some(Instant::now());
                    }
                }
                written => upload.settle(written),
            }
            if upload.failure.is_some() {
                io.forget_flush();
            }
            *reading = false;
            moved = Instant::now();
            slice = SLICE;
            // Do not let a fast upload hold back an answer.
            if read && !upload.is_over() {
                if let Some(filled) = now(|| io.fill()).await {
                    return Ok(Some(filled?));
                }
            }
        }
    }
}
