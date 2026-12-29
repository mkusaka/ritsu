//! Connection state shared by the whole and the split form.
//!
//! All state changes are synchronous. A future may be dropped at any await
//! point, because what it has read or queued is already recorded here.
use crate::{
    frame::{Decoder, Encoder, Event, Limits, Opcode, ProtocolError, Role},
    CloseFrame, Error, Message, Payload,
};
use ritsu::{
    coop::unconstrained,
    io::{AsyncRead, AsyncWrite},
    time::timeout_at,
};
use std::{
    collections::VecDeque,
    future::Future,
    io,
    num::NonZeroUsize,
    time::{Duration, Instant},
};

/// Answers kept while output is blocked, about 2 KiB. A peer that waits for
/// each of a few pings gets them all.
const MAX_PONGS: usize = 16;

/// Time to close the stream after an end that was not negotiated. Output may be
/// blocked then, and the application waits for the error.
const LEAVE: Duration = Duration::from_millis(100);

/// Time that a blocked write gets after its limit, so that a caller who comes
/// back late does not judge by its first attempt alone.
const CHANCE: Duration = Duration::from_millis(10);

/// Limits and timing of a connection.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Config {
    /// Bounds on received frames and messages.
    pub limits: Limits,
    /// Bytes requested from the stream at once. 16 KiB by default.
    pub read_buffer: usize,
    /// A new message waits while at least this many encoded bytes are unsent.
    /// 64 KiB by default. One message of any size is admitted below it.
    pub write_buffer: usize,
    /// While a send on an undivided connection is blocked, it stores received
    /// messages for later until they occupy at least this many bytes.
    /// 64 KiB by default. The last message may exceed it, up to
    /// [`Limits::max_message`]. Zero turns this off. See
    /// [`WebSocket`](crate::WebSocket#progress).
    pub read_ahead: usize,
    /// Send larger messages as several frames of at most this payload. Without
    /// a value, the default, each message is one frame.
    pub fragment_size: Option<NonZeroUsize>,
    /// Limit on the closing handshake, from the moment either side starts it.
    /// 5 seconds by default.
    pub close_timeout: Duration,
    /// Limit on the whole opening handshake in [`accept`](crate::accept) and
    /// [`connect`](crate::connect). 10 seconds by default.
    pub handshake_timeout: Option<Duration>,
    /// Fail when the stream takes no byte of pending output for this long. A
    /// slow peer that still reads is not affected. The time also counts between
    /// calls. Once the limit expires, a caller that may have returned late gets
    /// one last 10 ms retry window. Interruptions do not count as progress.
    /// 60 seconds by default. Without it, [`send`](crate::WebSocket::send) may wait forever.
    pub send_timeout: Option<Duration>,
    /// How long a client waits for the server to close the stream after the
    /// closing handshake, as RFC 6455 section 7.1.1 recommends. This leaves the
    /// `TIME_WAIT` state to the side that closes first. The outcome does not
    /// change how the connection ended. 1 second by default. Zero disables it.
    pub server_close_timeout: Duration,
    /// Send a ping after this much silence of the peer. 20 seconds by default and
    /// at least 1 millisecond. Pings are only sent while a receive is pending.
    pub ping_interval: Option<Duration>,
    /// End the connection if no byte arrived for this long and a receive still
    /// finds none. 60 seconds by default and at least 1 millisecond.
    /// Use a multiple of `ping_interval`, so that a live peer has answered.
    pub idle_timeout: Option<Duration>,
    /// End the connection after waiting this long in total for the rest of a
    /// message that has begun. Neither progress nor control frames between its
    /// fragments extend it. Only the time in which a receive waits for input
    /// counts, and that of a blocked send that also reads, see
    /// [`Self::read_ahead`]. So an application that pauses takes nothing from the
    /// peer. A send that detects expiry fails with [`Error::Closed`]. Receives
    /// deliver complete queued messages before reporting [`Error::MessageTimeout`].
    /// 5 minutes by default and at least 1 millisecond. A message of 16 MiB, the
    /// default of [`Limits::max_message`], then needs about 56 KB/s. Raise it for
    /// larger messages or slower peers.
    ///
    /// Without it, a peer can keep the memory of an unfinished message for as long
    /// as it sends a byte within each `idle_timeout`.
    pub message_timeout: Option<Duration>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            read_buffer: 16 << 10,
            write_buffer: 64 << 10,
            read_ahead: 64 << 10,
            fragment_size: None,
            close_timeout: Duration::from_secs(5),
            handshake_timeout: Some(Duration::from_secs(10)),
            send_timeout: Some(Duration::from_secs(60)),
            server_close_timeout: Duration::from_secs(1),
            ping_interval: Some(Duration::from_secs(20)),
            idle_timeout: Some(Duration::from_secs(60)),
            message_timeout: Some(Duration::from_secs(300)),
        }
    }
}

impl Config {
    /// Refuse values that would spin or block forever.
    pub(crate) fn check(&self) -> Result<(), Error> {
        let short = |span: Option<Duration>| span.is_some_and(|s| s < Duration::from_millis(1));
        if short(self.ping_interval) {
            return Err(Error::Config("ping_interval"));
        }
        if short(self.idle_timeout) {
            return Err(Error::Config("idle_timeout"));
        }
        if short(self.message_timeout) {
            return Err(Error::Config("message_timeout"));
        }
        if self.read_buffer == 0 {
            return Err(Error::Config("read_buffer"));
        }
        if self.write_buffer == 0 {
            return Err(Error::Config("write_buffer"));
        }
        Ok(())
    }
}

/// Unpredictable masking keys, drawn from the system in batches.
#[derive(Default)]
struct Keys(Vec<[u8; 4]>);

impl Keys {
    fn reserve(&mut self, count: usize) -> io::Result<()> {
        if self.0.len() < count {
            let mut fresh = vec![[0; 4]; count.max(32)];
            getrandom::fill(fresh.as_flattened_mut())?;
            self.0 = fresh;
        }
        Ok(())
    }
}

/// Frames handed to the stream. They are contiguous, so a partial write is
/// always continued before anything else is sent.
#[derive(Default)]
pub(crate) struct Chunk {
    bytes: Vec<u8>,
    sent: usize,
    /// The stream may still hold written bytes in a buffer of its own.
    unflushed: bool,
    /// Messages accepted up to the end of this chunk.
    messages: u64,
    /// The close frame is the last one.
    closes: bool,
    /// When to give up if the stream makes no progress. Kept here, because
    /// callers that also wait for input drop [`Self::send`] again and again.
    deadline: Option<Instant>,
    /// The deadline is the second one.
    late: bool,
}

pub(crate) enum Sent {
    Bytes(usize),
    Flushed,
}

impl Chunk {
    pub(crate) fn is_done(&self) -> bool {
        self.sent == self.bytes.len() && !self.unflushed
    }

    // Operations of the stream run without a cooperative budget here and
    // wherever this crate limits their time. The first poll then really tries,
    // so an expired deadline is not mistaken for a silent peer. The loops
    // around them have checkpoints.
    async fn step<W: AsyncWrite>(&self, writer: &mut W) -> io::Result<Sent> {
        loop {
            let result = match &self.bytes[self.sent..] {
                [] => unconstrained(writer.flush()).await.map(|()| Sent::Flushed),
                rest => unconstrained(writer.write(rest)).await.map(Sent::Bytes),
            };
            if !matches!(&result, Err(error) if error.kind() == io::ErrorKind::Interrupted) {
                return result;
            }
            // Retry inside the same timeout, even for an immediately ready error.
            ritsu::coop::yield_now().await;
        }
    }

    /// Write or flush once, for at most `limit` since the last progress. Return
    /// None if the limit passed. Dropping the future keeps the start of the
    /// wait. Pass the result to [`Outbound::sent`] without suspending.
    pub(crate) async fn send<W: AsyncWrite>(
        &mut self,
        writer: &mut W,
        limit: Option<Duration>,
    ) -> Option<io::Result<Sent>> {
        let Some(limit) = limit else {
            return Some(self.step(writer).await);
        };
        if self.deadline.is_none() {
            self.deadline = Instant::now().checked_add(limit);
        }
        loop {
            if let Ok(result) = timeout_at(self.deadline, self.step(writer)).await {
                self.deadline = None;
                self.late = false;
                return Some(result);
            }
            if self.late {
                return None;
            }
            // A caller that was away until now gives the peer another chance.
            self.late = true;
            self.deadline = Instant::now().checked_add(CHANCE);
        }
    }
}

#[test]
fn interruption_does_not_renew_a_stalled_write_or_flush() {
    struct Interrupted;
    impl AsyncWrite for Interrupted {
        async fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::Interrupted.into())
        }
        async fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::Interrupted.into())
        }
    }
    ritsu::LocalExecutor::new().run_until(async {
        for sent in [0, 1] {
            let mut chunk = Chunk {
                bytes: vec![1],
                sent,
                unflushed: sent != 0,
                deadline: Some(Instant::now()),
                late: true,
                ..Chunk::default()
            };
            assert!(chunk.send(&mut Interrupted, Some(CHANCE)).await.is_none());
        }
    });
}

/// How a connection ended. Every later receive reports it again.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Outcome {
    Closed,
    Protocol(ProtocolError),
    Eof,
    Io(io::ErrorKind),
    CloseTimeout,
    IdleTimeout,
    MessageTimeout,
}

impl Outcome {
    fn report(self) -> Result<Option<Message>, Error> {
        Err(match self {
            Self::Closed => return Ok(None),
            Self::Protocol(error) => Error::Protocol(error),
            Self::Eof => Error::Eof,
            Self::Io(kind) => io::Error::from(kind).into(),
            Self::CloseTimeout => Error::CloseTimeout,
            Self::IdleTimeout => Error::IdleTimeout,
            Self::MessageTimeout => Error::MessageTimeout,
        })
    }
}

/// Why nothing can be sent any more. The stream may end inside a frame.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Stop {
    Io(io::ErrorKind),
    Stalled,
    CloseTimeout,
    Ended,
}

/// What a receive has to do next.
#[derive(Clone, Copy)]
enum Phase {
    Open,
    Failed(ProtocolError),
    PeerClosed,
    /// The outcome is certain. The stream still has to learn of the end.
    Ending(Outcome),
    Over(Outcome),
}

pub(crate) struct Outbound {
    role: Role,
    encoder: Encoder,
    keys: Keys,
    fragment_size: usize,
    write_buffer: usize,
    pub(crate) send_timeout: Option<Duration>,
    close_timeout: Duration,
    server_close_timeout: Duration,
    /// Complete frames of accepted messages.
    queue: Vec<u8>,
    /// Bytes of the current chunk that the stream has not taken, wherever that
    /// chunk is.
    in_flight: usize,
    /// Unsent answers, oldest first, at most [`MAX_PONGS`].
    pongs: VecDeque<Vec<u8>>,
    ping: bool,
    last_ping: Option<Instant>,
    close: Option<Option<CloseFrame>>,
    closing: bool,
    close_sent: bool,
    close_deadline: Option<Instant>,
    /// End of the wait for the server to close the stream.
    eof_deadline: Option<Instant>,
    pub(crate) accepted: u64,
    /// Accepted messages that the stream has taken completely.
    delivered: u64,
    /// Bytes taken by the stream, to detect progress.
    pub(crate) written: u64,
    pub(crate) peer_close: Option<CloseFrame>,
    peer_closed: bool,
    failure: Option<ProtocolError>,
    stop: Option<Stop>,
    /// Decided, but not reported before the stream was closed for writing.
    ending: Option<Outcome>,
    end_deadline: Option<Instant>,
    outcome: Option<Outcome>,
}

impl Outbound {
    pub(crate) fn new(role: Role, config: &Config) -> Self {
        Self {
            role,
            encoder: Encoder::new(role),
            keys: Keys::default(),
            fragment_size: config.fragment_size.map_or(usize::MAX, NonZeroUsize::get),
            write_buffer: config.write_buffer,
            send_timeout: config.send_timeout,
            close_timeout: config.close_timeout,
            server_close_timeout: config.server_close_timeout,
            queue: Vec::new(),
            in_flight: 0,
            pongs: VecDeque::new(),
            ping: false,
            last_ping: None,
            close: None,
            closing: false,
            close_sent: false,
            close_deadline: None,
            eof_deadline: None,
            accepted: 0,
            delivered: 0,
            written: 0,
            peer_close: None,
            peer_closed: false,
            failure: None,
            stop: None,
            ending: None,
            end_deadline: None,
            outcome: None,
        }
    }

    /// Whether frames wait for a chunk.
    pub(crate) fn pending(&self) -> bool {
        self.ping || !self.pongs.is_empty() || self.close.is_some() || !self.queue.is_empty()
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stop.is_some()
    }

    fn usable(&self) -> Result<(), Error> {
        Err(match self.stop {
            None => return Ok(()),
            Some(Stop::Io(kind)) => io::Error::from(kind).into(),
            Some(Stop::Stalled) => Error::SendTimeout,
            Some(Stop::CloseTimeout) => Error::CloseTimeout,
            Some(Stop::Ended) => Error::Closed,
        })
    }

    /// Whether a message may be accepted. False asks for a flush first.
    pub(crate) fn has_room(&self) -> Result<bool, Error> {
        self.usable()?;
        if self.closing {
            return Err(Error::Closed);
        }
        Ok(self.in_flight + self.queue.len() < self.write_buffer)
    }

    /// Accept a whole message or nothing.
    pub(crate) fn queue(&mut self, payload: Payload<'_>) -> Result<(), Error> {
        self.has_room()?;
        let bytes = payload.as_bytes();
        let frames = bytes.len().div_ceil(self.fragment_size).max(1);
        // The only step that can fail comes before the first change.
        self.reserve_keys(frames)?;
        let mut opcode = match payload {
            Payload::Text(_) => Opcode::Text,
            Payload::Binary(_) => Opcode::Binary,
        };
        let mut rest = bytes;
        loop {
            let (part, tail) = rest.split_at(rest.len().min(self.fragment_size));
            let fin = tail.is_empty();
            let mut queue = std::mem::take(&mut self.queue);
            self.encode(fin, opcode, part, &mut queue);
            self.queue = queue;
            if fin {
                break;
            }
            (rest, opcode) = (tail, Opcode::Continuation);
        }
        self.accepted += 1;
        Ok(())
    }

    fn reserve_keys(&mut self, count: usize) -> io::Result<()> {
        match self.role {
            Role::Client => self.keys.reserve(count),
            Role::Server => Ok(()),
        }
    }

    fn encode(&mut self, fin: bool, opcode: Opcode, payload: &[u8], out: &mut Vec<u8>) {
        let key = match self.role {
            Role::Client => self.keys.0.pop(),
            Role::Server => None,
        };
        self.encoder
            .encode(fin, opcode, payload, key, out)
            .expect("callers reserve keys and keep frames in order");
    }

    /// Prepare the next frames if the chunk is finished. Return whether there is
    /// work. After a stop this succeeds only if every message was delivered.
    /// The close frame comes last, after every accepted message.
    pub(crate) fn load(&mut self, chunk: &mut Chunk) -> Result<bool, Error> {
        if let Err(error) = self.usable() {
            return if self.delivered == self.accepted {
                Ok(false)
            } else {
                Err(error)
            };
        }
        if !chunk.is_done() {
            return Ok(true);
        }
        if !self.pending() {
            return Ok(false);
        }
        if let Err(error) = self.reserve_keys(self.pongs.len() + 2) {
            self.halt(Stop::Io(error.kind()));
            return Err(error.into());
        }
        let mut bytes = std::mem::take(&mut chunk.bytes);
        bytes.clear();
        // Do not keep the memory of an unusually large message.
        if bytes.capacity() > self.write_buffer.saturating_mul(2) {
            bytes = Vec::new();
        }
        while let Some(payload) = self.pongs.pop_front() {
            self.encode(true, Opcode::Pong, &payload, &mut bytes);
        }
        if std::mem::take(&mut self.ping) {
            self.encode(true, Opcode::Ping, b"", &mut bytes);
        }
        if bytes.is_empty() {
            std::mem::swap(&mut bytes, &mut self.queue);
        } else {
            bytes.append(&mut self.queue);
        }
        let close = self.close.take();
        let closes = close.is_some();
        if let Some(close) = close {
            let payload = close.map(|frame| frame.to_bytes()).unwrap_or_default();
            self.encode(true, Opcode::Close, &payload, &mut bytes);
        }
        self.in_flight = bytes.len();
        *chunk = Chunk {
            bytes,
            messages: self.accepted,
            closes,
            ..Chunk::default()
        };
        Ok(true)
    }

    /// Record one step of [`Chunk::send`]. An error is final for this
    /// direction, but the peer may have sent messages that are still readable.
    pub(crate) fn sent(
        &mut self,
        chunk: &mut Chunk,
        result: Option<io::Result<Sent>>,
    ) -> Result<(), Error> {
        let stop = match result {
            Some(Ok(Sent::Flushed)) => {
                chunk.unflushed = false;
                self.delivered = chunk.messages;
                self.close_sent |= chunk.closes;
                return Ok(());
            }
            Some(Ok(Sent::Bytes(count)))
                if (1..=chunk.bytes.len() - chunk.sent).contains(&count) =>
            {
                chunk.sent += count;
                chunk.unflushed = true;
                self.in_flight -= count.min(self.in_flight);
                self.written += count as u64;
                return Ok(());
            }
            Some(Err(error)) => {
                self.halt(Stop::Io(error.kind()));
                return Err(error.into());
            }
            Some(Ok(Sent::Bytes(0))) => Stop::Io(io::ErrorKind::WriteZero),
            Some(Ok(Sent::Bytes(_))) => Stop::Io(io::ErrorKind::InvalidData),
            None => Stop::Stalled,
        };
        self.halt(stop);
        self.usable()
    }

    /// Give up on output. The first reason stays.
    pub(crate) fn halt(&mut self, stop: Stop) {
        if self.stop.is_none() {
            self.stop = Some(stop);
            self.queue = Vec::new();
            self.in_flight = 0;
            self.pongs = VecDeque::new();
            self.ping = false;
            self.close = None;
        }
    }

    /// Decide the outcome and the limit for closing the stream. Both stay the
    /// same if a receive is dropped and repeated.
    fn end(&mut self, outcome: Outcome) {
        self.halt(Stop::Ended);
        self.ending = Some(outcome);
        let least = Instant::now().checked_add(LEAVE);
        // After a proper close, the rest of its time is available.
        let orderly = matches!(outcome, Outcome::Closed | Outcome::Protocol(_));
        self.end_deadline = least.max(self.close_deadline.filter(|_| orderly));
    }

    /// The limit on output, once either side started to close.
    pub(crate) fn output_deadline(&self) -> Option<Instant> {
        self.close_deadline.filter(|_| self.stop.is_none())
    }

    /// Whether the peer was told about the close, as far as it still listens.
    pub(crate) fn close_result(&self) -> Result<(), Error> {
        if self.close_sent || matches!(self.ending, Some(Outcome::Closed)) {
            return Ok(());
        }
        self.usable()
    }

    /// Only the first call has an effect.
    pub(crate) fn start_close(&mut self, frame: Option<CloseFrame>) {
        if !self.closing {
            self.closing = true;
            self.close_deadline = Instant::now().checked_add(self.close_timeout);
            if self.stop.is_none() {
                self.close = Some(frame);
            }
        }
    }

    fn phase(&self) -> Phase {
        if let (None, Some(outcome)) = (self.outcome, self.ending) {
            return Phase::Ending(outcome);
        }
        match (self.outcome, self.failure) {
            (Some(outcome), _) => Phase::Over(outcome),
            (None, Some(error)) => Phase::Failed(error),
            (None, None) if self.peer_closed => Phase::PeerClosed,
            _ => Phase::Open,
        }
    }

    fn apply(&mut self, event: Event) -> Option<Message> {
        match event {
            Event::Message(message) => return Some(message),
            Event::Ping(payload) if !self.closing => {
                // Only the latest ping needs an answer, so a flood may push out
                // older ones.
                if self.pongs.len() == MAX_PONGS {
                    self.pongs.pop_front();
                }
                self.pongs.push_back(payload);
            }
            Event::Ping(_) | Event::Pong(_) => {}
            Event::Close(frame) => {
                self.peer_closed = true;
                self.start_close(frame.as_ref().map(|frame| frame.code().into()));
                self.peer_close = frame;
            }
        }
        None
    }
}

/// Received bytes that are not decoded yet.
pub(crate) struct Input {
    bytes: Vec<u8>,
    start: usize,
    /// Bytes to ask for at once.
    limit: usize,
}

/// Memory that stays while a connection waits, enough for short messages.
const IDLE: usize = 1024;

impl Input {
    /// Replace what is left by new input. Dropping the future loses none.
    pub(crate) async fn read<R: AsyncRead>(&mut self, reader: &mut R) -> io::Result<usize> {
        // Keep a large buffer only while the peer fills it.
        if self.bytes.len() <= IDLE && self.bytes.capacity() > IDLE {
            self.bytes = Vec::new();
        }
        self.bytes.clear();
        self.start = 0;
        reader.read_append(&mut self.bytes, self.limit).await
    }
}

pub(crate) struct Inbound {
    decoder: Decoder,
    input: Input,
    last_received: Instant,
    ping_interval: Option<Duration>,
    idle_timeout: Option<Duration>,
    message_timeout: Option<Duration>,
    /// How long receives and blocked sends that read waited for the rest of the
    /// current frame or message.
    waited: Duration,
    /// The final attempt after an expired deadline was made.
    probed: bool,
    /// Complete messages that a blocked send received.
    inbox: VecDeque<Message>,
    inbox_bytes: usize,
    read_ahead: usize,
    /// Reading ended during a send. The next receive reports it.
    ended: Option<Outcome>,
}

/// Stored bytes, including the message itself, so that empty ones count.
fn cost(message: &Message) -> usize {
    size_of::<Message>() + Payload::from(message).as_bytes().len()
}

enum Step {
    Message(Message),
    Again,
    NeedInput,
}

impl Inbound {
    /// `buffered` holds bytes that arrived together with the handshake.
    pub(crate) fn new(role: Role, config: &Config, buffered: Vec<u8>) -> Self {
        Self {
            decoder: Decoder::new(role, config.limits),
            input: Input {
                bytes: buffered,
                start: 0,
                limit: config.read_buffer,
            },
            last_received: Instant::now(),
            ping_interval: config.ping_interval,
            idle_timeout: config.idle_timeout,
            message_timeout: config.message_timeout,
            waited: Duration::ZERO,
            probed: false,
            inbox: VecDeque::new(),
            inbox_bytes: 0,
            read_ahead: config.read_ahead,
            ended: None,
        }
    }

    fn take(&mut self) -> Option<Message> {
        let message = self.inbox.pop_front()?;
        self.inbox_bytes -= cost(&message);
        Some(message)
    }

    /// Record a finished read.
    fn received(&mut self, result: io::Result<usize>) {
        match result {
            Ok(0) => self.ended = Some(Outcome::Eof),
            Ok(count) if count != self.input.bytes.len() => {
                self.ended = Some(Outcome::Io(io::ErrorKind::InvalidData));
            }
            Ok(_) => self.last_received = Instant::now(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => self.ended = Some(Outcome::Io(error.kind())),
        }
    }

    fn unfinished(&self) -> bool {
        !self.decoder.is_idle()
    }

    fn reads_ahead(&self) -> bool {
        self.inbox_bytes < self.read_ahead && self.ended.is_none()
    }

    /// Count the time of a blocked send for an unfinished message, unless the
    /// send does not read.
    pub(crate) fn clock(&mut self) -> Option<Stopwatch<'_>> {
        let counts = self.unfinished() && self.reads_ahead();
        counts.then(|| Stopwatch(&mut self.waited, Instant::now()))
    }

    /// Take input on behalf of a blocked send, waiting until `end` for a single
    /// read. Return whether there was any.
    pub(crate) async fn read_ahead<R: AsyncRead>(
        &mut self,
        reader: &mut R,
        out: &mut Outbound,
        end: Instant,
    ) -> bool {
        let mut progress = false;
        let mut may_read = true;
        while self.reads_ahead() && matches!(out.phase(), Phase::Open) {
            ritsu::coop::checkpoint().await;
            match self.step(out) {
                Step::Message(message) => {
                    self.inbox_bytes += cost(&message);
                    self.inbox.push_back(message);
                }
                Step::Again => {}
                Step::NeedInput => {
                    // As in `advance`, a close has a deadline of its own.
                    let limit = self.message_timeout.filter(|_| !out.closing);
                    let expired = self.unfinished() && limit.is_some_and(|l| l <= self.waited);
                    if expired && self.probed {
                        self.ended = Some(Outcome::MessageTimeout);
                        out.halt(Stop::Ended);
                    }
                    if !may_read || self.ended.is_some() {
                        break;
                    }
                    may_read = false;
                    self.probed = expired;
                    let result = {
                        let start = self.unfinished().then(Instant::now);
                        let _clock = start.map(|start| Stopwatch(&mut self.waited, start));
                        timeout_at(end, unconstrained(self.input.read(reader))).await
                    };
                    match result {
                        Err(_) => break,
                        Ok(result) => self.received(result),
                    }
                }
            }
            progress = true;
        }
        progress
    }

    fn step(&mut self, out: &mut Outbound) -> Step {
        let Input { bytes, start, .. } = &mut self.input;
        if *start == bytes.len() {
            return Step::NeedInput;
        }
        match self.decoder.decode(&mut bytes[*start..]) {
            Ok((used, event)) => {
                *start += used;
                // The next one may begin in the same input.
                if self.decoder.is_idle() {
                    self.waited = Duration::ZERO;
                }
                match event.and_then(|event| out.apply(event)) {
                    Some(message) => Step::Message(message),
                    None => Step::Again,
                }
            }
            Err(error) => {
                out.failure = Some(error);
                out.start_close(Some(error.close_code().into()));
                Step::Again
            }
        }
    }
}

/// Why [`Link::wait`] returned.
pub(crate) enum Waited {
    Read(io::Result<usize>),
    /// The state changed. Look again.
    Changed,
    /// `wake` passed, and a read attempted since then found no input.
    Expired,
}

/// The stream side of a receive.
pub(crate) trait Link: Send {
    fn with_out<T>(&mut self, run: impl FnOnce(&mut Outbound) -> T) -> T;
    /// Send everything pending, no longer than the closing handshake may take.
    fn finish(&mut self) -> impl Future<Output = ()> + Send;
    /// Close the stream for writing, so that the peer sees a proper end. The
    /// caller sets the limit. A failure has no consequence.
    fn close_write(&mut self) -> impl Future<Output = ()> + Send;
    /// Wait for input while pending output makes progress. Write errors are
    /// only recorded.
    fn wait(
        &mut self,
        input: &mut Input,
        wake: Option<Instant>,
    ) -> impl Future<Output = Waited> + Send;
}

/// Let the server close the stream first. Input after its close frame has no
/// meaning. Errors end the wait like EOF.
async fn wait_for_server<L: Link>(link: &mut L, input: &mut Input) {
    let end = link.with_out(|out| {
        let wait = out.role == Role::Client && !out.server_close_timeout.is_zero();
        if wait && out.eof_deadline.is_none() {
            out.eof_deadline = Instant::now().checked_add(out.server_close_timeout);
        }
        out.eof_deadline
    });
    while end.is_some_and(|end| Instant::now() < end) {
        ritsu::coop::checkpoint().await;
        match link.wait(input, end).await {
            Waited::Read(Ok(0)) => return,
            Waited::Read(Err(error)) if error.kind() != io::ErrorKind::Interrupted => return,
            _ => {}
        }
    }
}

/// Receive the next message. None reports a completed closing handshake.
pub(crate) async fn receive<L: Link>(
    link: &mut L,
    inbound: &mut Inbound,
) -> Result<Option<Message>, Error> {
    loop {
        ritsu::coop::checkpoint().await;
        if let Some(message) = inbound.take() {
            return Ok(Some(message));
        }
        let outcome = match link.with_out(|out| out.phase()) {
            Phase::Open => match advance(link, inbound).await {
                Progress::Message(message) => return Ok(Some(message)),
                Progress::Again => continue,
                Progress::End(outcome) => outcome,
            },
            Phase::Over(outcome) => return outcome.report(),
            Phase::Ending(outcome) => {
                // Without this a TLS stream looks truncated.
                let end = link.with_out(|out| out.end_deadline);
                let _ = timeout_at(end, link.close_write()).await;
                link.with_out(|out| out.outcome = Some(outcome));
                continue;
            }
            Phase::Failed(error) => {
                link.finish().await;
                Outcome::Protocol(error)
            }
            Phase::PeerClosed => {
                link.finish().await;
                // A peer that closed its stream at once does not need a reply. Of
                // output that stalled before, the application already knows.
                let done = link.with_out(|out| {
                    let failed = matches!(out.stop, Some(Stop::Io(_) | Stop::Stalled));
                    let done = out.close_sent || failed;
                    out.halt(Stop::Ended);
                    done
                });
                if done {
                    wait_for_server(link, &mut inbound.input).await;
                    Outcome::Closed
                } else {
                    Outcome::CloseTimeout
                }
            }
        };
        link.with_out(|out| out.end(outcome));
    }
}

/// Adds the time until it is dropped, so that a dropped call counts as well.
pub(crate) struct Stopwatch<'a>(&'a mut Duration, Instant);

impl Drop for Stopwatch<'_> {
    fn drop(&mut self) {
        *self.0 = self.0.saturating_add(self.1.elapsed());
    }
}

enum Progress {
    Message(Message),
    Again,
    End(Outcome),
}

/// Decode buffered input or wait for more.
async fn advance<L: Link>(link: &mut L, inbound: &mut Inbound) -> Progress {
    match link.with_out(|out| inbound.step(out)) {
        Step::Message(message) => return Progress::Message(message),
        Step::Again => return Progress::Again,
        Step::NeedInput => {}
    }
    if let Some(outcome) = inbound.ended {
        return Progress::End(outcome);
    }
    let now = Instant::now();
    let last_received = inbound.last_received;
    let after = |start: Instant, span: Option<Duration>| start.checked_add(span?);
    // What is left for a message that has begun.
    let unfinished = inbound.unfinished();
    let left = inbound.message_timeout.filter(|_| unfinished);
    let rest = after(now, left.map(|span| span.saturating_sub(inbound.waited)));
    // Keepalive ends when a close starts, which has a deadline of its own.
    let (limit, ping, expiry) = link.with_out(|out| {
        if out.closing {
            return (out.close_deadline, None, Outcome::CloseTimeout);
        }
        let quiet = out
            .last_ping
            .map_or(last_received, |t| t.max(last_received));
        let mut ping = after(quiet, inbound.ping_interval);
        if ping.is_some_and(|due| due <= now) {
            out.ping = true;
            out.last_ping = Some(now);
            ping = after(now, inbound.ping_interval);
        }
        let idle = after(last_received, inbound.idle_timeout);
        match rest {
            Some(rest) if idle.is_none_or(|idle| rest < idle) => {
                (Some(rest), ping, Outcome::MessageTimeout)
            }
            _ => (idle, ping, Outcome::IdleTimeout),
        }
    });
    let expired = limit.is_some_and(|limit| limit <= now);
    if !expired {
        inbound.probed = false;
    } else if inbound.probed {
        return Progress::End(expiry);
    } else {
        // The application may have been busy until now, so nothing was sent or
        // read in time. Try both once more. More input after that does not
        // extend the limit of a close.
        ritsu::coop::yield_now().await;
    }
    let wake = limit.into_iter().chain(ping).min();
    let waited = {
        let _clock = unfinished.then(|| Stopwatch(&mut inbound.waited, Instant::now()));
        link.wait(&mut inbound.input, wake).await
    };
    match waited {
        Waited::Read(result) => {
            inbound.probed = expired;
            inbound.received(result);
        }
        Waited::Expired => inbound.probed = expired,
        Waited::Changed => {}
    }
    Progress::Again
}
