//! Connection state shared by the whole and the split form.
//!
//! All state changes are synchronous. A future may be dropped at any await
//! point, because what it has read or queued is already recorded here.
use crate::{
    frame::{Decoder, Encoder, Event, Limits, Opcode, ProtocolError, Role},
    CloseFrame, Error, Message, Payload,
};
use ritsu::io::{timeout_at, AsyncWrite, Elapsed};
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

/// Limits and timing of a connection.
#[derive(Debug, Clone)]
pub struct Config {
    /// Bounds on received frames and messages.
    pub limits: Limits,
    /// Bytes requested from the stream at once. 16 KiB by default.
    pub read_buffer: usize,
    /// A new message waits while at least this many encoded bytes are unsent.
    /// 64 KiB by default. One message of any size is admitted below it.
    pub write_buffer: usize,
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
    /// calls, but a call always tries to write before it gives up. Off by
    /// default, so that [`send`](crate::WebSocket::send) waits for the peer.
    pub send_timeout: Option<Duration>,
    /// How long a client waits for the server to close the stream after the
    /// closing handshake, as RFC 6455 section 7.1.1 recommends. This leaves the
    /// `TIME_WAIT` state to the side that closes first. The outcome does not
    /// change how the connection ended. 1 second by default. Zero disables it.
    pub server_close_timeout: Duration,
    /// Send a ping after this much silence of the peer. Off by default. Pings
    /// are only sent while a receive is pending.
    pub ping_interval: Option<Duration>,
    /// Fail a pending receive if no byte arrived for this long. Off by default.
    /// Use a multiple of `ping_interval`, so that a live peer has answered.
    pub idle_timeout: Option<Duration>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            read_buffer: 16 << 10,
            write_buffer: 64 << 10,
            fragment_size: None,
            close_timeout: Duration::from_secs(5),
            handshake_timeout: Some(Duration::from_secs(10)),
            send_timeout: None,
            server_close_timeout: Duration::from_secs(1),
            ping_interval: None,
            idle_timeout: None,
        }
    }
}

/// Unpredictable masking keys, drawn from the system in batches.
#[derive(Debug, Default)]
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

/// Bytes handed to the stream. Frames are contiguous, so a partial write is
/// always continued before anything else is sent.
#[derive(Debug, Default)]
pub(crate) struct Chunk {
    bytes: Vec<u8>,
    sent: usize,
    /// When the stream was first asked to take the next byte.
    stalled: Option<Instant>,
}

impl Chunk {
    pub(crate) fn rest(&self) -> &[u8] {
        &self.bytes[self.sent..]
    }
    /// Write once, for at most `limit` since the last progress. Return None if
    /// the limit passed. Dropping the future keeps the start of the wait.
    pub(crate) async fn write<W: AsyncWrite>(
        &mut self,
        writer: &mut W,
        limit: Option<Duration>,
    ) -> Option<io::Result<usize>> {
        let Some(limit) = limit else {
            return Some(writer.write(self.rest()).await);
        };
        let since = *self.stalled.get_or_insert_with(Instant::now);
        let end = since.checked_add(limit);
        let mut result = bounded(end, writer.write(self.rest())).await;
        if result.is_err() {
            // The caller may have been away, or the attempt lacked budget.
            ritsu::coop::yield_now().await;
            result = bounded(end, writer.write(self.rest())).await;
        }
        self.stalled = None;
        result.ok()
    }

    /// Record a finished write of a prefix of [`Self::rest`].
    fn commit(&mut self, count: usize) -> io::Result<()> {
        match count {
            0 => Err(io::ErrorKind::WriteZero.into()),
            n if n > self.rest().len() => Err(io::ErrorKind::InvalidData.into()),
            n => {
                self.sent += n;
                Ok(())
            }
        }
    }
}

/// What a receive has to do next.
#[derive(Clone, Copy)]
enum Phase {
    Open,
    Failed(ProtocolError),
    PeerClosed,
    Finished,
}

#[derive(Debug)]
pub(crate) struct Outbound {
    role: Role,
    encoder: Encoder,
    keys: Keys,
    fragment_size: usize,
    write_buffer: usize,
    close_timeout: Duration,
    /// Complete frames of accepted messages.
    queue: Vec<u8>,
    /// Unsent answers, oldest first, at most [`MAX_PONGS`].
    pongs: VecDeque<Vec<u8>>,
    ping: bool,
    close: Option<Option<CloseFrame>>,
    closing: bool,
    close_deadline: Option<Instant>,
    last_ping: Option<Instant>,
    pub(crate) accepted: u64,
    pub(crate) peer_close: Option<CloseFrame>,
    peer_closed: bool,
    failure: Option<ProtocolError>,
    finished: bool,
    /// Output was given up. The stream may end inside a frame.
    abandoned: bool,
    broken: Option<Broken>,
    pub(crate) send_timeout: Option<Duration>,
    server_close_timeout: Duration,
    /// End of the wait for the server to close the stream.
    eof_deadline: Option<Instant>,
}

/// Why the output direction is unusable.
#[derive(Debug, Clone, Copy)]
enum Broken {
    Io(io::ErrorKind),
    Stalled,
}

impl Outbound {
    pub(crate) fn new(role: Role, config: &Config) -> Self {
        Self {
            role,
            encoder: Encoder::new(role),
            keys: Keys::default(),
            fragment_size: config.fragment_size.map_or(usize::MAX, NonZeroUsize::get),
            write_buffer: config.write_buffer.max(1),
            close_timeout: config.close_timeout,
            queue: Vec::new(),
            pongs: VecDeque::new(),
            ping: false,
            close: None,
            closing: false,
            close_deadline: None,
            last_ping: None,
            accepted: 0,
            peer_close: None,
            peer_closed: false,
            failure: None,
            finished: false,
            abandoned: false,
            broken: None,
            send_timeout: config.send_timeout,
            server_close_timeout: config.server_close_timeout,
            eof_deadline: None,
        }
    }

    /// Whether the next chunk would contain anything.
    pub(crate) fn pending(&self) -> bool {
        let slots = self.ping || !self.pongs.is_empty() || self.close.is_some();
        self.usable().is_ok() && (slots || !self.queue.is_empty())
    }

    fn usable(&self) -> Result<(), Error> {
        match self.broken {
            Some(Broken::Io(kind)) => Err(io::Error::from(kind).into()),
            Some(Broken::Stalled) => Err(Error::SendTimeout),
            None if self.abandoned => Err(Error::Closed),
            None => Ok(()),
        }
    }

    /// Whether a message may be accepted. False asks for a flush first.
    pub(crate) fn has_room(&self, unsent: usize) -> Result<bool, Error> {
        self.usable()?;
        if self.closing {
            return Err(Error::Closed);
        }
        Ok(unsent + self.queue.len() < self.write_buffer)
    }

    /// Accept a whole message or nothing.
    pub(crate) fn queue(&mut self, payload: Payload<'_>) -> Result<(), Error> {
        self.has_room(0)?;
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

    /// Replace a finished chunk by all pending frames. Return whether there are
    /// any. The close frame comes last, after every accepted message.
    pub(crate) fn refill(&mut self, chunk: &mut Chunk) -> Result<bool, Error> {
        debug_assert!(chunk.rest().is_empty());
        self.usable()?;
        if let Err(error) = self.reserve_keys(self.pongs.len() + 2) {
            self.broken = Some(Broken::Io(error.kind()));
            self.abandon();
            return Err(error.into());
        }
        (chunk.sent, chunk.stalled) = (0, None);
        chunk.bytes.clear();
        // Do not keep the memory of an unusually large message.
        if chunk.bytes.capacity() > 2 * self.write_buffer {
            chunk.bytes = Vec::new();
        }
        while let Some(payload) = self.pongs.pop_front() {
            self.encode(true, Opcode::Pong, &payload, &mut chunk.bytes);
        }
        if std::mem::take(&mut self.ping) {
            self.encode(true, Opcode::Ping, b"", &mut chunk.bytes);
        }
        if chunk.bytes.is_empty() {
            std::mem::swap(&mut chunk.bytes, &mut self.queue);
        } else {
            chunk.bytes.append(&mut self.queue);
        }
        if let Some(close) = self.close.take() {
            let payload = close.map(|frame| frame.to_bytes()).unwrap_or_default();
            self.encode(true, Opcode::Close, &payload, &mut chunk.bytes);
        }
        Ok(!chunk.bytes.is_empty())
    }

    /// Record the outcome of one write. An error is final for this direction,
    /// but the peer may have sent messages that are still readable.
    pub(crate) fn wrote(
        &mut self,
        chunk: &mut Chunk,
        result: Option<io::Result<usize>>,
    ) -> Result<(), Error> {
        let Some(result) = result else {
            self.broken = Some(Broken::Stalled);
            self.abandon();
            *chunk = Chunk::default();
            return Err(Error::SendTimeout);
        };
        match result.and_then(|count| chunk.commit(count)) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(error) => {
                self.broken = Some(Broken::Io(error.kind()));
                self.abandon();
                *chunk = Chunk::default();
                Err(error.into())
            }
            Ok(()) => Ok(()),
        }
    }

    fn abandon(&mut self) {
        self.abandoned = true;
        self.queue = Vec::new();
        self.pongs = VecDeque::new();
        self.ping = false;
        self.close = None;
    }

    /// Only the first call has an effect.
    pub(crate) fn start_close(&mut self, frame: Option<CloseFrame>) {
        if !self.closing {
            self.closing = true;
            self.close = Some(frame);
            self.close_deadline = Instant::now().checked_add(self.close_timeout);
        }
    }

    fn phase(&self) -> Phase {
        match self.failure {
            _ if self.finished => Phase::Finished,
            Some(error) => Phase::Failed(error),
            None if self.peer_closed => Phase::PeerClosed,
            None => Phase::Open,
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

#[derive(Debug)]
pub(crate) struct Inbound {
    decoder: Decoder,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    last_received: Instant,
    ping_interval: Option<Duration>,
    idle_timeout: Option<Duration>,
}

enum Step {
    Message(Message),
    Again,
    NeedInput,
}

impl Inbound {
    /// `buffered` holds bytes that arrived together with the handshake.
    pub(crate) fn new(role: Role, config: &Config, mut buffered: Vec<u8>) -> Self {
        let end = buffered.len();
        buffered.resize(end.max(config.read_buffer).max(1), 0);
        Self {
            decoder: Decoder::new(role, config.limits),
            buffer: buffered,
            start: 0,
            end,
            last_received: Instant::now(),
            ping_interval: config.ping_interval,
            idle_timeout: config.idle_timeout,
        }
    }

    fn step(&mut self, out: &mut Outbound) -> Step {
        if self.start == self.end {
            return Step::NeedInput;
        }
        match self.decoder.decode(&mut self.buffer[self.start..self.end]) {
            Ok((used, event)) => {
                self.start += used;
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

/// The stream side of a receive.
pub(crate) trait Link: Send {
    fn with_out<T>(&mut self, run: impl FnOnce(&mut Outbound) -> T) -> T;
    /// Send everything pending.
    fn flush(&mut self) -> impl Future<Output = Result<(), Error>> + Send;
    /// Wait for input while pending output makes progress. Return None at
    /// `wake` or when there may be other work. Write errors are only recorded.
    fn wait(
        &mut self,
        buffer: &mut [u8],
        wake: Option<Instant>,
    ) -> impl Future<Output = Option<io::Result<usize>>> + Send;
}

/// Run until `end`, or without a limit. A ready future wins over expiry.
pub(crate) async fn bounded<F: Future>(end: Option<Instant>, run: F) -> Result<F::Output, Elapsed> {
    match end {
        Some(end) => timeout_at(end, run).await,
        None => Ok(run.await),
    }
}

/// Send the final close frame before its deadline, then give up on output.
/// Return whether time was sufficient.
async fn finish_output<L: Link>(link: &mut L) -> bool {
    let end = link.with_out(|out| out.close_deadline);
    let done = bounded(end, link.flush()).await.is_ok();
    link.with_out(Outbound::abandon);
    done
}

/// Let the server close the stream first. Input after its close frame has no
/// meaning. Errors end the wait like EOF.
async fn wait_for_server<L: Link>(link: &mut L, buffer: &mut [u8]) {
    let end = link.with_out(|out| {
        let wait = out.role == Role::Client && !out.server_close_timeout.is_zero();
        if wait && out.eof_deadline.is_none() {
            out.eof_deadline = Instant::now().checked_add(out.server_close_timeout);
        }
        out.eof_deadline
    });
    while end.is_some_and(|end| Instant::now() < end) {
        ritsu::coop::checkpoint().await;
        match link.wait(buffer, end).await {
            Some(Ok(0)) => return,
            Some(Err(error)) if error.kind() != io::ErrorKind::Interrupted => return,
            _ => {}
        }
    }
}

/// Receive the next message. None reports a completed closing handshake.
pub(crate) async fn receive<L: Link>(
    link: &mut L,
    inbound: &mut Inbound,
) -> Result<Option<Message>, Error> {
    let mut probed = false;
    loop {
        ritsu::coop::checkpoint().await;
        match link.with_out(|out| out.phase()) {
            Phase::Open => {}
            Phase::Finished => return Ok(None),
            Phase::Failed(error) => {
                finish_output(link).await;
                return Err(Error::Protocol(error));
            }
            Phase::PeerClosed => {
                let done = finish_output(link).await;
                wait_for_server(link, &mut inbound.buffer).await;
                link.with_out(|out| out.finished = true);
                return if done {
                    Ok(None)
                } else {
                    Err(Error::CloseTimeout)
                };
            }
        }
        let now = Instant::now();
        let last_received = inbound.last_received;
        let after = |start: Instant, span: Option<Duration>| start.checked_add(span?);
        let (wake, idle, step) = link.with_out(|out| {
            if out.closing {
                // Input that is always ready must not extend the deadline.
                let end = out.close_deadline;
                if end.is_some_and(|end| end <= now) {
                    return (end, None, None);
                }
                return (end, None, Some(inbound.step(out)));
            }
            let idle = after(last_received, inbound.idle_timeout);
            let quiet = out
                .last_ping
                .map_or(last_received, |t| t.max(last_received));
            let mut ping = after(quiet, inbound.ping_interval);
            if ping.is_some_and(|due| due <= now) {
                out.ping = true;
                out.last_ping = Some(now);
                ping = after(now, inbound.ping_interval);
            }
            let wake = idle.into_iter().chain(ping).min();
            (wake, idle, Some(inbound.step(out)))
        });
        match step {
            None => return Err(Error::CloseTimeout),
            Some(Step::Message(message)) => return Ok(Some(message)),
            Some(Step::Again) => continue,
            Some(Step::NeedInput) => {}
        }
        match link.wait(&mut inbound.buffer, wake).await {
            Some(Ok(0)) => return Err(Error::Eof),
            Some(Ok(count)) => {
                if count > inbound.buffer.len() {
                    return Err(io::Error::from(io::ErrorKind::InvalidData).into());
                }
                (inbound.start, inbound.end) = (0, count);
                inbound.last_received = Instant::now();
            }
            Some(Err(error)) if error.kind() == io::ErrorKind::Interrupted => {}
            Some(Err(error)) => return Err(error.into()),
            None if idle.is_some_and(|end| end <= Instant::now()) => {
                if probed {
                    return Err(Error::IdleTimeout);
                }
                // The caller may have been busy while input arrived, and the
                // last read may have lacked budget. Try once with a fresh one.
                probed = true;
                ritsu::coop::yield_now().await;
            }
            None => {}
        }
    }
}
