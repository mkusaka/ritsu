//! Connection state shared by the whole and the split form.
//!
//! All state changes are synchronous. A future may be dropped at any await
//! point, because what it has read or queued is already recorded here.
use crate::{
    frame::{Decoder, Event, Limits, Opcode, ProtocolError, Role},
    CloseFrame, Error, Message, Payload,
};
use ritsu::{
    coop::{self, unconstrained},
    io::{append_some, AsyncRead, AsyncWrite},
    time::{self, timeout_at, Timer},
};
use std::{
    collections::VecDeque,
    future::{poll_fn, Future},
    io::{self, Error as IoError, ErrorKind},
    num::NonZeroUsize,
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

#[path = "outgoing.rs"]
mod outgoing;
#[path = "waits.rs"]
pub(crate) mod waits;
use outgoing::Frames;

/// Time to close the stream after an end that was not negotiated. Output may be
/// blocked then, and the application waits for the error.
const LEAVE: Duration = Duration::from_millis(100);

/// Time that a blocked write gets after its limit, so that a caller who comes
/// back late does not judge by its first attempt alone.
const CHANCE: Duration = Duration::from_millis(10);

/// Turns of the task that an attempt after its limit gets while each one is
/// interrupted. A stream that never stops waking its task still ends. Not a
/// time, which a loaded machine uses up without looking.
const REPEATS: u32 = 256;

/// Passes wakes on to the task and remembers that there was one.
struct Alarm {
    rung: AtomicBool,
    task: Waker,
}
impl Wake for Alarm {
    fn wake(self: Arc<Self>) {
        self.rung.store(true, Ordering::Release);
        self.task.wake_by_ref();
    }
}

/// As `timeout_at`, but a pending poll after the limit counts only if it did not
/// wake the task. See [`again`].
///
/// `attempt` in the transport of ritsu-http is the same rule for its own futures, and
/// `timeout` of ritsu gives one more turn only (decision 0370). A change of the rule
/// belongs in all three.
pub(crate) async fn attempt<F: Future>(
    end: Option<Instant>,
    make: impl FnOnce() -> F,
) -> Option<F::Output> {
    let mut future = pin!(make());
    match timeout_at(end, future.as_mut()).await {
        Ok(output) => Some(output),
        Err(_) => again(|| future).await,
    }
}

/// Start a fresh deadline on the first pending poll, without replacing or
/// repolling the operation while arming the timer.
pub(crate) fn attempt_deferred<'a, F: Future + 'a, D: FnOnce() -> Option<Instant> + 'a>(
    mut future: Pin<&'a mut F>,
    deadline: D,
) -> impl Future<Output = Option<F::Output>> + 'a {
    enum State<D> {
        Fresh(D),
        Running(Timer),
        Untimed,
        Expired(u32),
    }
    let mut state = State::Fresh(deadline);
    poll_fn(move |cx| {
        if let State::Expired(left) = &mut state {
            return poll_again(future.as_mut(), cx, left);
        }
        if let Poll::Ready(output) = future.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        if matches!(state, State::Fresh(_)) {
            let State::Fresh(deadline) = std::mem::replace(&mut state, State::Untimed) else {
                unreachable!()
            };
            if let Some(end) = deadline() {
                state = State::Running(Timer::at(end));
            }
        }
        if let State::Running(timer) = &mut state {
            if Pin::new(timer).poll(cx).is_ready() {
                state = State::Expired(REPEATS);
                let State::Expired(left) = &mut state else {
                    unreachable!()
                };
                return poll_again(future.as_mut(), cx, left);
            }
        }
        Poll::Pending
    })
}

/// Look once more after a limit. Pending counts only if nothing has woken the task
/// since. An interrupted call or a spent budget wakes it, and says nothing about the
/// peer. Such polls repeat, at most [`REPEATS`] times.
/// Made here, because an async function would store an argument twice.
async fn again<F: Future>(make: impl FnOnce() -> F) -> Option<F::Output> {
    let mut future = pin!(make());
    let mut left = REPEATS;
    poll_fn(|cx| poll_again(future.as_mut(), cx, &mut left)).await
}

fn poll_again<F: Future>(
    future: Pin<&mut F>,
    cx: &mut Context<'_>,
    left: &mut u32,
) -> Poll<Option<F::Output>> {
    let alarm = Arc::new(Alarm {
        rung: AtomicBool::new(false),
        task: cx.waker().clone(),
    });
    let waker = Waker::from(alarm.clone());
    let poll = coop::look(|| future.poll(&mut Context::from_waker(&waker)));
    waits::settle(waits::look(poll, alarm.rung.load(Ordering::Acquire)), left)
}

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
    /// finds none. A read that was immediately ready is timed only if it
    /// leaves an unfinished message or a subsequent read has to wait.
    /// 60 seconds by default and at least 1 millisecond. Use a multiple of
    /// `ping_interval`, so that a live peer has answered.
    pub idle_timeout: Option<Duration>,
    /// End the connection when a message is still unfinished this long after its
    /// first byte or fragment arrived. This is elapsed time on the runtime clock:
    /// neither progress nor control frames between its fragments extend it, and
    /// time in which the application does not receive counts too. The limit is
    /// checked when a receive, or a blocked send that also reads (see
    /// [`Self::read_ahead`]), needs more input, which after each read includes a
    /// peer whose input is always ready. One more read is then tried, so decoding
    /// continues for at most two reads of [`Self::read_buffer`] after the limit.
    /// A send that detects expiry fails with [`Error::Closed`]. Receives deliver
    /// complete queued messages before reporting [`Error::MessageTimeout`].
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

#[path = "chunk.rs"]
mod chunk;
pub(crate) type Chunk = chunk::Chunk<Instant>;

pub(crate) enum Sent {
    Bytes(usize),
    Flushed,
}

impl Chunk {
    // Operations of the stream run without a cooperative budget here and
    // wherever this crate limits their time. The first poll then really tries,
    // so an expired deadline is not mistaken for a silent peer. The loops
    // around them have checkpoints.
    async fn step<W: AsyncWrite>(rest: &[u8], writer: &mut W) -> io::Result<Sent> {
        loop {
            let result = match rest {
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

    /// Write or flush once, for at most `limit` since the last progress.
    /// `finish` receives None if the limit passed. A dropped wait keeps its start.
    pub(crate) async fn send<W: AsyncWrite, T>(
        &mut self,
        writer: &mut W,
        limit: Option<Duration>,
        finish: impl FnOnce(&mut Self, Option<io::Result<Sent>>) -> T + Send,
    ) -> T {
        let rest = &self.bytes[self.sent..];
        let result = if let Some(limit) = limit {
            loop {
                let result = {
                    let mut step = pin!(Self::step(rest, writer));
                    attempt_deferred(step.as_mut(), || {
                        waits::arm(&mut self.deadline, limit, time::now)
                    })
                    .await
                };
                // A caller that was away until now gives the peer one more chance.
                if !waits::retry_write(
                    &mut self.deadline,
                    &mut self.late,
                    result.is_some(),
                    CHANCE,
                    time::now,
                ) {
                    break result;
                }
            }
        } else {
            Some(Self::step(rest, writer).await)
        };
        finish(self, result)
    }
}

#[test]
fn exhausted_acceptance_count_leaves_the_queue_unchanged() {
    let mut out = Outbound::new(Role::Server, &Config::default());
    out.accepted = u64::MAX - 1;
    out.queue("x".into()).unwrap();
    assert!(out.queue("y".into()).is_err());
    assert_eq!(out.accepted, u64::MAX);
    assert_eq!(out.frames.queue, b"\x81\x01x");
}

#[test]
fn byte_progress_survives_a_counter_rollover() {
    let mut out = Outbound::new(Role::Server, &Config::default());
    let mut chunk = Chunk::empty();
    out.queue("x".into()).unwrap();
    out.load(&mut chunk).unwrap();
    out.written = u64::MAX;
    out.sent(&mut chunk, Some(Ok(Sent::Bytes(1)))).unwrap();
    assert_ne!(out.written, u64::MAX);
    assert_eq!(chunk.remaining(), b"\x01x");
}

#[test]
fn invalid_write_counts_stop_without_replaying_the_prefix() {
    for (count, expected) in [
        (0, ErrorKind::WriteZero),
        (usize::MAX, ErrorKind::InvalidData),
    ] {
        let mut out = Outbound::new(Role::Server, &Config::default());
        let mut chunk = Chunk::empty();
        out.queue("x".into()).unwrap();
        assert!(out.load(&mut chunk).unwrap());
        out.sent(&mut chunk, Some(Ok(Sent::Bytes(1)))).unwrap();
        let result = out.sent(&mut chunk, Some(Ok(Sent::Bytes(count))));
        assert!(matches!(result, Err(Error::Io(e)) if e.kind() == expected));
        assert_eq!(chunk.remaining(), b"\x01x");
        assert!(matches!(out.load(&mut chunk), Err(Error::Io(e)) if e.kind() == expected));
    }
}

#[test]
fn ping_and_message_deadlines_do_not_move_the_idle_limit() {
    let start = time::now();
    let tick = Duration::from_secs(1);
    let ka = waits::KeepAlive {
        received: start,
        interval: Some(2 * tick),
        idle: Some(3 * tick),
    };
    let mut last = None;
    let mut ping = false;
    let now = start + 2 * tick;
    let rest = waits::message(now, true, Some(3 * tick), 2 * tick);
    let plan = ka.plan(now, rest, None, &mut last, &mut ping);
    assert!(ping && !plan.expired);
    assert_eq!(last, Some(now));
    assert_eq!(plan.wake, Some(start + 3 * tick));
    assert!(matches!(plan.expiry, Outcome::IdleTimeout));
    let mut end = None;
    waits::arm(&mut end, tick, || start);
    waits::arm(&mut end, tick, || panic!("rearmed a live deadline"));
    let closing = ka.plan(now, rest, Some(end), &mut last, &mut ping);
    assert!(closing.expired && matches!(closing.expiry, Outcome::CloseTimeout));
    assert_eq!(closing.wake, Some(start + tick));
}

#[test]
fn a_ready_complete_message_leaves_the_clock_untouched() {
    let config = Config::default();
    let mut out = Outbound::new(Role::Server, &config);
    let mut input = Inbound::new(Role::Server, &config, b"\x82\x80\0\0\0\0".to_vec());
    let before = input.keepalive.received;
    input.received(Ok(6), false);
    assert!(matches!(input.step(&mut out), Step::Message(_)));
    assert_eq!(input.begun, None);
    assert!(input.untimed);
    assert_eq!(input.keepalive.received, before);
}

#[test]
fn a_message_ends_its_time_but_interleaved_control_does_not() {
    let config = Config::default();
    let mut out = Outbound::new(Role::Server, &config);
    // One byte of a fragmented UTF-8 scalar, masked with a zero key.
    let mut inbound = Inbound::new(Role::Server, &config, b"\x01\x81\0\0\0\0\xe2".to_vec());
    assert!(matches!(inbound.step(&mut out), Step::Again));
    let begun = inbound.begun;
    assert!(begun.is_some());
    // Ping, final continuation, then a separate empty binary message in one read.
    inbound.input.bytes = b"\x89\x80\0\0\0\0\x80\x82\0\0\0\0\x82\xac\x82\x80\0\0\0\0".to_vec();
    inbound.input.start = 0;
    assert!(matches!(inbound.step(&mut out), Step::Again));
    assert!(out.pending());
    assert_eq!(inbound.begun, begun);
    assert!(matches!(inbound.step(&mut out), Step::Message(Message::Text(text)) if text == "€"));
    assert_eq!(inbound.begun, None);
    assert!(
        matches!(inbound.step(&mut out), Step::Message(Message::Binary(bytes)) if bytes.is_empty())
    );
    assert!(matches!(inbound.step(&mut out), Step::NeedInput));
}

#[test]
fn large_buffered_message_charges_headers_but_not_payload() {
    let config = Config::default();
    let mut out = Outbound::new(Role::Server, &config);
    let mut wire = Vec::new();
    let mut encoder = crate::frame::Encoder::new(Role::Client);
    let payload = vec![7; TURN];
    for part in 0..4 {
        let opcode = if part == 0 {
            Opcode::Binary
        } else {
            Opcode::Continuation
        };
        encoder
            .encode(part == 3, opcode, &payload, Some([0; 4]), &mut wire)
            .unwrap();
    }
    let mut inbound = Inbound::new(Role::Server, &config, wire);
    for end in 1..=4 {
        assert!(matches!(inbound.step(&mut out), Step::Again));
        assert_eq!(inbound.input.start, end * TURN);
        assert_eq!(inbound.work, end * 8);
    }
    assert!(
        matches!(inbound.step(&mut out), Step::Message(Message::Binary(bytes)) if bytes == payload.repeat(4))
    );
    assert_eq!(inbound.work, 32);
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
                deadline: Some(time::now()),
                late: true,
                ..Chunk::empty()
            };
            assert!(chunk
                .send(&mut Interrupted, Some(CHANCE), |_, result| result)
                .await
                .is_none());
        }
    });
}

#[path = "shutdown.rs"]
mod shutdown;
pub(crate) use shutdown::Stop;
use shutdown::{Outcome, Phase, Shutdown};

#[test]
fn terminal_errors_keep_the_stream_kind() {
    for kind in [
        ErrorKind::ConnectionReset,
        ErrorKind::TimedOut,
        ErrorKind::UnexpectedEof,
    ] {
        assert!(
            matches!(Outcome::Io(kind).report(io::Error::from), Err(Error::Io(e)) if e.kind() == kind)
        );
        assert!(
            matches!(shutdown::usable(Some(Stop::Io(kind)), io::Error::from), Err(Error::Io(e)) if e.kind() == kind)
        );
    }
}

pub(crate) struct Outbound {
    role: Role,
    frames: Frames,
    keys: Keys,
    fragment_size: usize,
    write_buffer: usize,
    pub(crate) send_timeout: Option<Duration>,
    close_timeout: Duration,
    server_close_timeout: Duration,
    /// Bytes of the current chunk that the stream has not taken, wherever that
    /// chunk is.
    in_flight: usize,
    last_ping: Option<Instant>,
    close_sent: bool,
    closing: waits::Closing,
    pub(crate) accepted: u64,
    /// Accepted messages that the stream has taken completely.
    delivered: u64,
    /// Bytes taken by the stream, to detect progress.
    pub(crate) written: u64,
    /// Chunks that reached the end of their flush.
    pub(crate) flushes: u64,
    pub(crate) peer_close: Option<CloseFrame>,
    shutdown: Shutdown,
}

impl Outbound {
    pub(crate) fn new(role: Role, config: &Config) -> Self {
        Self {
            role,
            frames: Frames::new(role),
            keys: Keys::default(),
            fragment_size: config.fragment_size.map_or(usize::MAX, NonZeroUsize::get),
            write_buffer: config.write_buffer,
            send_timeout: config.send_timeout,
            close_timeout: config.close_timeout,
            server_close_timeout: config.server_close_timeout,
            in_flight: 0,
            last_ping: None,
            close_sent: false,
            closing: waits::Closing::new(),
            accepted: 0,
            delivered: 0,
            written: 0,
            flushes: 0,
            peer_close: None,
            shutdown: Shutdown::new(),
        }
    }

    /// Whether frames wait for a chunk.
    pub(crate) fn pending(&self) -> bool {
        self.frames.pending()
    }

    pub(crate) fn stopped(&self) -> bool {
        self.shutdown.stop.is_some()
    }

    fn usable(&self) -> Result<(), Error> {
        shutdown::usable(self.shutdown.stop, io::Error::from)
    }

    /// Whether a message may be accepted. False asks for a flush first.
    pub(crate) fn has_room(&self) -> Result<bool, Error> {
        self.usable()?;
        if !self.frames.accepting() {
            return Err(Error::Closed);
        }
        if self.accepted == u64::MAX {
            return Err(io::Error::other("WebSocket message count exhausted").into());
        }
        Ok(self.in_flight + self.frames.queue.len() < self.write_buffer)
    }

    /// Accept a whole message or nothing.
    pub(crate) fn queue(&mut self, payload: Payload<'_>) -> Result<(), Error> {
        self.has_room()?;
        self.queue_checked(payload)
    }

    /// Append immediately after `has_room` succeeded, without an intervening state change.
    pub(crate) fn queue_checked(&mut self, payload: Payload<'_>) -> Result<(), Error> {
        let bytes = payload.as_bytes();
        // The only step that can fail comes before the first change.
        if self.role == Role::Client {
            self.keys
                .reserve(outgoing::needed(bytes.len(), self.fragment_size))?;
        }
        let opcode = match payload {
            Payload::Text(_) => Opcode::Text,
            Payload::Binary(_) => Opcode::Binary,
        };
        self.frames
            .append(&mut self.keys.0, bytes, self.fragment_size, opcode);
        self.accepted += 1;
        Ok(())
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
        match self.frames.next(chunk) {
            outgoing::Next::Resume => return Ok(true),
            outgoing::Next::Idle => return Ok(false),
            outgoing::Next::Load => {}
        }
        if self.role == Role::Client {
            if let Err(error) = self.keys.reserve(self.frames.pongs.len() + 2) {
                self.halt(Stop::Io(error.kind()));
                return Err(error.into());
            }
        }
        let mut bytes = chunk.recycle();
        // Retain ordinary chunks, but the configured threshold can be usize::MAX.
        #[deny(clippy::arithmetic_side_effects)]
        if bytes.capacity() > self.write_buffer.saturating_mul(2) {
            bytes = Vec::new();
        }
        self.in_flight = self
            .frames
            .load(&mut self.keys.0, bytes, chunk, self.accepted);
        Ok(true)
    }

    /// [`Self::load`] for a flush that began when [`Self::flushes`] was `start`.
    /// What was queued then is in the chunk of that moment or in the next one.
    /// After two chunks there is nothing left to wait for, although pings that
    /// arrived meanwhile may have queued more answers.
    pub(crate) fn load_owed(&mut self, chunk: &mut Chunk, start: u64) -> Result<bool, Error> {
        if self.flushes.wrapping_sub(start) >= 2 {
            return Ok(false);
        }
        self.load(chunk)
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
                chunk.flushed(&mut self.delivered, &mut self.close_sent);
                self.flushes = self.flushes.wrapping_add(1);
                return Ok(());
            }
            Some(Ok(Sent::Bytes(count))) if chunk.advance(count) => {
                self.in_flight -= count.min(self.in_flight);
                self.written = self.written.wrapping_add(count as u64);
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

    pub(crate) fn first_flush(&mut self, chunk: &mut Chunk, done: bool) -> bool {
        let done = chunk.first_flush(
            done,
            self.send_timeout.is_some(),
            &mut self.delivered,
            &mut self.close_sent,
        );
        if done {
            self.flushes = self.flushes.wrapping_add(1);
        }
        done
    }

    /// Give up on output. The first reason stays.
    pub(crate) fn halt(&mut self, stop: Stop) {
        if self.shutdown.halt(stop) {
            self.frames.discard_frames();
            self.in_flight = 0;
        }
    }

    /// Decide the outcome and the limit for closing the stream. Both stay the
    /// same if a receive is dropped and repeated.
    fn end(&mut self, outcome: Outcome) {
        self.halt(Stop::Ended);
        let least = time::now().checked_add(LEAVE);
        self.shutdown
            .decide(outcome, least, self.closing.deadline());
    }

    #[inline]
    pub(crate) fn is_closing(&self) -> bool {
        self.frames.closing
    }

    /// The limit on output, once either side started to close.
    pub(crate) fn output_deadline(&self) -> Option<Instant> {
        self.closing.deadline().filter(|_| !self.stopped())
    }

    /// Whether the peer was told about the close, as far as it still listens.
    pub(crate) fn close_result(&self) -> Result<(), Error> {
        if self.close_sent || matches!(self.shutdown.ending, Some(Outcome::Closed)) {
            return Ok(());
        }
        self.usable()
    }

    /// Only the first call has an effect.
    pub(crate) fn start_close(&mut self, frame: Option<CloseFrame>) {
        if self.frames.start(frame, self.stopped()) {
            self.arm_close();
        }
    }

    fn arm_close(&mut self) {
        self.closing.start(self.close_timeout, time::now);
    }

    fn apply_control(&mut self, event: Event) {
        let (_, started) = self.frames.apply(
            event,
            self.stopped(),
            &mut self.shutdown.peer_closed,
            &mut self.peer_close,
        );
        if started {
            self.arm_close();
        }
    }
}

/// Received bytes that are not decoded yet.
pub(crate) struct Input {
    bytes: Vec<u8>,
    start: usize,
    /// Bytes to ask for at once.
    limit: usize,
}

/// Received bytes other than payload of data messages in one turn of the task. They
/// stand for the number of frames, which can be far more than payload explains.
const TURN: usize = 16 * 1024;

/// Memory that stays while a connection waits, enough for short messages.
const IDLE: usize = 1024;

impl Input {
    /// Replace what is left by new input. Dropping the future loses none.
    pub(crate) async fn read<R: AsyncRead>(&mut self, reader: &mut R) -> io::Result<usize> {
        // A cancelled read leaves an empty buffer, not evidence of a small read.
        if !self.bytes.is_empty() && self.bytes.len() <= IDLE && self.bytes.capacity() > IDLE {
            self.bytes = Vec::new();
        }
        self.bytes.clear();
        self.start = 0;
        append_some(reader, &mut self.bytes, self.limit).await
    }
}

#[test]
fn a_pending_probe_does_not_discard_the_large_read_buffer() {
    struct Pending;
    impl AsyncRead for Pending {
        async fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            std::future::pending().await
        }
    }
    let mut bytes = vec![0; 20_000];
    bytes.truncate(10_000);
    let mut input = Input {
        bytes,
        start: 10_000,
        limit: 16 << 10,
    };
    let capacity = input.bytes.capacity();
    let mut reader = Pending;
    for _ in 0..2 {
        {
            let read = pin!(input.read(&mut reader));
            assert!(read
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        assert_eq!(input.bytes.capacity(), capacity);
    }
}

pub(crate) struct Inbound {
    decoder: Decoder,
    input: Input,
    keepalive: waits::KeepAlive,
    message_timeout: Option<Duration>,
    /// Bytes counted towards [`TURN`].
    work: usize,
    /// When the first input of the unfinished frame or message arrived.
    begun: Option<Instant>,
    /// A ready read has not needed a clock yet.
    untimed: bool,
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
            keepalive: waits::KeepAlive {
                received: time::now(),
                interval: config.ping_interval,
                idle: config.idle_timeout,
            },
            message_timeout: config.message_timeout,
            work: 0,
            begun: None,
            untimed: false,
            probed: false,
            inbox: VecDeque::new(),
            inbox_bytes: 0,
            read_ahead: config.read_ahead,
            ended: None,
        }
    }

    /// Before each step. Many small frames in one read end the turn as well.
    async fn checkpoint(&mut self) {
        if self.work >= TURN {
            self.work = 0;
            ritsu::coop::yield_now().await;
        }
        ritsu::coop::checkpoint().await;
    }

    fn take(&mut self) -> Option<Message> {
        let message = self.inbox.pop_front()?;
        self.inbox_bytes -= cost(&message);
        Some(message)
    }

    /// Record a finished read.
    fn received(&mut self, result: io::Result<usize>, timed: bool) {
        match result {
            Ok(0) => self.ended = Some(Outcome::Eof),
            Ok(count) if count != self.input.bytes.len() => {
                self.ended = Some(Outcome::Io(io::ErrorKind::InvalidData));
            }
            Ok(_) => {
                self.untimed = !timed;
                if timed {
                    self.keepalive.received = time::now();
                }
            }
            Err(error) => self.ended = Some(Outcome::Io(error.kind())),
        }
    }

    pub(crate) fn unfinished(&self) -> bool {
        !self.decoder.is_idle()
    }

    fn reads_ahead(&self) -> bool {
        self.inbox_bytes < self.read_ahead && self.ended.is_none()
    }

    /// How long ago the unfinished message began at `now`.
    fn age(&self, now: Instant) -> Duration {
        self.begun
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }

    /// Take input on behalf of a blocked send, waiting until `end` for a single
    /// read. Return whether there was any.
    pub(crate) async fn read_ahead<R: AsyncRead>(
        &mut self,
        reader: &mut R,
        out: &mut Outbound,
        end: Instant,
    ) -> bool {
        let end = Some(end);
        let mut progress = false;
        let mut may_read = true;
        while self.reads_ahead() && matches!(out.shutdown.phase(), Phase::Open) {
            self.checkpoint().await;
            match self.step(out) {
                Step::Message(message) => {
                    self.inbox_bytes += cost(&message);
                    self.inbox.push_back(message);
                }
                Step::Again => {}
                Step::NeedInput => {
                    // As in `wait_for_input`, a close has a deadline of its own.
                    let expired = waits::ahead_expired(
                        out.frames.closing,
                        self.unfinished(),
                        self.message_timeout,
                        self.begun.map_or(Duration::ZERO, |at| {
                            time::now().saturating_duration_since(at)
                        }),
                    );
                    if expired && self.probed {
                        self.ended = Some(Outcome::MessageTimeout);
                        out.halt(Stop::Ended);
                    }
                    if !may_read || self.ended.is_some() {
                        break;
                    }
                    may_read = false;
                    self.probed = expired;
                    match attempt(end, || unconstrained(self.input.read(reader))).await {
                        None => break,
                        Some(result) => self.received(result, true),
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
        // A large read or handshake suffix must not bypass the turn check.
        let end = bytes.len().min(*start + TURN);
        let given = self.decoder.gathered() + (end - *start);
        let event = self.decoder.buffered(&mut bytes[..end], start);
        let payload = match &event {
            Ok(Some(Event::Message(message))) => Payload::from(message).as_bytes().len(),
            Ok(_) => self.decoder.gathered(),
            Err(_) => given,
        };
        // What the step took and did not turn into payload.
        self.work += given.saturating_sub(payload + (end - *start));
        match event {
            Ok(Some(Event::Message(message))) => {
                // Delivery proves the decoder is between messages, even with unread input.
                self.begun = None;
                Step::Message(message)
            }
            Ok(event) => {
                if self.decoder.is_idle() {
                    self.begun = None;
                } else if self.begun.is_none() {
                    if self.untimed {
                        self.keepalive.received = time::now();
                        self.untimed = false;
                    }
                    self.begun = Some(self.keepalive.received);
                }
                if let Some(event) = event {
                    out.apply_control(event);
                }
                Step::Again
            }
            Err(error) => {
                if out.frames.reject(&mut out.shutdown, error) {
                    out.arm_close();
                }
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
    /// `wake` passed, and a read attempted since then found no input. Only
    /// interruptions without end can hide some.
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
        out.closing
            .server(wait, out.server_close_timeout, time::now)
    });
    while end.is_some_and(|end| time::now() < end) {
        ritsu::coop::checkpoint().await;
        match link.wait(input, end).await {
            Waited::Read(Ok(0)) => return,
            Waited::Read(Err(_)) => return,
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
        inbound.checkpoint().await;
        if let Some(message) = inbound.take() {
            return Ok(Some(message));
        }
        let outcome = match link.with_out(|out| out.shutdown.phase()) {
            Phase::Open => {
                match link.with_out(|out| inbound.step(out)) {
                    Step::Message(message) => return Ok(Some(message)),
                    Step::Again => continue,
                    Step::NeedInput => {}
                }
                match wait_for_input(link, inbound).await {
                    Some(outcome) => outcome,
                    None => continue,
                }
            }
            Phase::Over(outcome) => return outcome.report(io::Error::from),
            Phase::Ending(outcome, end) => {
                // Without this a TLS stream looks truncated.
                let _ = attempt(end, || link.close_write()).await;
                link.with_out(|out| out.shutdown.finished(outcome));
                continue;
            }
            Phase::Failed(error) => {
                link.finish().await;
                Outcome::Protocol(error)
            }
            Phase::PeerClosed => {
                link.finish().await;
                let result = link.with_out(|out| {
                    let result = out.shutdown.peer_result(out.close_sent);
                    out.halt(Stop::Ended);
                    result
                });
                if matches!(result, Outcome::Closed) {
                    wait_for_server(link, &mut inbound.input).await;
                }
                result
            }
        };
        link.with_out(|out| out.end(outcome));
    }
}

/// Wait when there is nothing left to decode. Return an outcome only if input ended.
async fn wait_for_input<L: Link>(link: &mut L, inbound: &mut Inbound) -> Option<Outcome> {
    if let Some(outcome) = inbound.ended {
        return Some(outcome);
    }
    let unfinished = inbound.unfinished();
    if !unfinished && !link.with_out(|out| out.frames.closing) {
        let result = {
            let mut read = pin!(link.wait(&mut inbound.input, None));
            poll_fn(|cx| Poll::Ready(read.as_mut().poll(cx))).await
        };
        if let Poll::Ready(Waited::Read(result)) = result {
            inbound.probed = false;
            inbound.received(result, false);
            return inbound.ended;
        }
    }
    let now = time::now();
    if inbound.untimed {
        inbound.keepalive.received = now;
        inbound.untimed = false;
    }
    let rest = waits::message(now, unfinished, inbound.message_timeout, inbound.age(now));
    let waits::Wait {
        wake,
        expired,
        expiry,
    } = link.with_out(|out| {
        inbound.keepalive.plan(
            now,
            rest,
            out.frames.closing.then_some(out.closing.deadline()),
            &mut out.last_ping,
            &mut out.frames.ping,
        )
    });
    if waits::exhausted(&mut inbound.probed, expired) {
        return Some(expiry);
    }
    if expired {
        // The application may have been busy until now, so nothing was sent or
        // read in time. Try both once more. More input after that does not
        // extend the limit of a close.
        ritsu::coop::yield_now().await;
    }
    match link.wait(&mut inbound.input, wake).await {
        Waited::Read(result) => {
            inbound.probed = expired;
            inbound.received(result, true);
        }
        Waited::Expired => inbound.probed = expired,
        Waited::Changed => {}
    }
    None
}
