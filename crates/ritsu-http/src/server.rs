//! One server connection. Requests are handled strictly in order.
use crate::{
    monitor::{Monitor, Stage},
    proto::{
        encode_chunk, encode_interim, encode_last_chunk, encode_response, BodyDecoder, BodyEvent,
        BodyLength, Framing, Headers, InvalidHeader, Limits, Method, ParseError, RequestHead,
        RequestParser, Status, Version,
    },
    transport::{guarded, now, Stopwatch, Transport},
    upgrade::Upgraded,
    Error,
};
use ritsu::{
    future::{either, Either},
    io::{AsyncRead, AsyncWrite},
    sync::{CancellationToken, Notify},
    time::timeout,
};
use ritsu_http_proto::encode_dated_response;
use std::{
    fmt,
    future::Future,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Limits for one server connection. Durations too long to represent as a
/// deadline never expire.
///
/// The defaults suit a server that faces untrusted clients. No wait for a
/// client is unlimited, and a request body cannot arrive arbitrarily slowly.
/// A service whose clients pause inside a body must relax
/// [min_body_rate](Self::min_body_rate), and one that accepts large uploads
/// [body_total_timeout](Self::body_total_timeout).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ServerConfig {
    /// Parser limits.
    pub limits: Limits,
    /// Longest wait for the first byte of a request.
    pub idle_timeout: Duration,
    /// Age from which the next response is the last, against clients that hold
    /// a place for ever with a request now and then. The default is one hour.
    /// The first response whose head is written after that carries
    /// `Connection: close`, and the connection ends once it is complete.
    ///
    /// The age never cuts anything off. A response in progress continues for
    /// as long as it needs, and so does a stream taken by an upgrade. An idle
    /// connection waits for its next request until
    /// [idle_timeout](Self::idle_timeout) as before.
    pub max_connection_age: Duration,
    /// Longest time from the first byte of a request to the end of its head.
    pub header_timeout: Duration,
    /// Largest request body, counted in decoded bytes, so without the sizes
    /// and extensions of chunks. The default is 1 MiB. A read that finds a
    /// longer body fails with [Error::BodyTooLarge], before any byte if the
    /// length is announced, and the client gets 413 if the handler gives up.
    ///
    /// The limit holds for every way to read a body, also for
    /// [Exchange::read_to_end] with a larger argument. A route that expects
    /// more calls [Exchange::limit_body]. None removes the limit, so that a
    /// handler reading in pieces must bound the body itself.
    pub max_body_bytes: Option<u64>,
    /// Longest wait for each piece of a request body.
    pub body_timeout: Duration,
    /// Longest total time spent waiting for one request body. Time between
    /// reads belongs to the handler and does not count. The default is 10
    /// minutes, enough for the default of
    /// [max_body_bytes](Self::max_body_bytes) at 14 kbit/s.
    ///
    /// Raise it together with the size limit. 1 GiB within 10 minutes needs
    /// 14 Mbit/s. With [Duration::MAX] only the size limit and
    /// [min_body_rate](Self::min_body_rate) bound the time.
    pub body_total_timeout: Duration,
    /// Slowest acceptable request body, against clients that send just
    /// enough to avoid the other timeouts. The default is
    /// [BodyRate::default]. Use None for bodies that legitimately pause, such
    /// as interactive streams.
    pub min_body_rate: Option<BodyRate>,
    /// Longest wait for each partial write to make progress.
    pub write_timeout: Duration,
    /// Slowest acceptable reader of a response, against clients that take a
    /// few bytes now and then to hold a connection. The default is
    /// [BodyRate::default]. Only time spent in blocked writes counts, so a
    /// response that is produced slowly is not affected. Bytes count once the
    /// system has buffered them. A client that is too slow loses the rest of
    /// its response.
    pub min_response_rate: Option<BodyRate>,
    /// Unread request body bytes discarded to keep a connection usable.
    /// A connection with more unread data is closed instead.
    pub max_drain_bytes: u64,
    /// Longest time to protect a response from being cut off. Input that
    /// arrives at a closed socket makes the system reset the connection,
    /// and the client may lose what it has not read yet. So a connection
    /// that ends is first closed in one direction, and then waits this long
    /// after its last response for the client to close as well. An idle
    /// connection has usually waited longer already and closes at once.
    ///
    /// Also the longest time to discard the unread rest of a request body
    /// before the next request.
    pub drain_timeout: Duration,
}
/// A lower bound on the speed of a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct BodyRate {
    /// Average bytes required for each second of waiting. Zero requires
    /// nothing.
    pub bytes_per_second: u64,
    /// Waiting time allowed in addition, for round trips and slow starts.
    pub grace: Duration,
}
/// 240 bytes per second after a grace period of 30 seconds. Even a poor
/// mobile connection is much faster.
impl Default for BodyRate {
    fn default() -> Self {
        Self {
            bytes_per_second: 240,
            grace: Duration::from_secs(30),
        }
    }
}
impl BodyRate {
    pub(crate) fn allowance(self, received: u64) -> Duration {
        let seconds = received as f64 / self.bytes_per_second as f64;
        Duration::try_from_secs_f64(seconds)
            .unwrap_or(Duration::MAX)
            .saturating_add(self.grace)
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            idle_timeout: Duration::from_secs(60),
            max_connection_age: Duration::from_secs(60 * 60),
            header_timeout: Duration::from_secs(10),
            max_body_bytes: Some(1 << 20),
            body_timeout: Duration::from_secs(30),
            body_total_timeout: Duration::from_secs(10 * 60),
            min_body_rate: Some(BodyRate::default()),
            write_timeout: Duration::from_secs(30),
            min_response_rate: Some(BodyRate::default()),
            max_drain_bytes: 64 * 1024,
            drain_timeout: Duration::from_secs(1),
        }
    }
}

/// A complete response with a body in memory. Debug output contains the length
/// of the body and leaves out the values that [Headers] hides.
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    /// A final status, so not 1xx.
    pub status: Status,
    /// Fields other than those describing the connection or body length.
    pub headers: Headers,
    /// Sent with Content-Length. Must be empty for 204, 205 and 304.
    pub body: Vec<u8>,
}
impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("body", &format_args!("{} bytes", self.body.len()))
            .finish()
    }
}
impl Response {
    /// A response without fields or body.
    pub fn new(status: Status) -> Self {
        Self {
            status,
            headers: Headers::new(),
            body: Vec::new(),
        }
    }

    /// A UTF-8 plain text response.
    pub fn text(status: Status, body: impl Into<String>) -> Self {
        let mut response = Self::new(status).body(body.into());
        let added = response
            .headers
            .append("Content-Type", "text/plain; charset=utf-8");
        debug_assert!(added.is_ok());
        response
    }

    /// Add a header field.
    pub fn header(mut self, name: &str, value: impl AsRef<[u8]>) -> Result<Self, InvalidHeader> {
        self.headers.append(name, value)?;
        Ok(self)
    }

    /// Add header fields, such as those of a rejected handshake.
    pub fn headers<N: AsRef<str>, V: AsRef<[u8]>>(
        mut self,
        pairs: impl IntoIterator<Item = (N, V)>,
    ) -> Result<Self, InvalidHeader> {
        for (name, value) in pairs {
            self.headers.append(name.as_ref(), value)?;
        }
        Ok(self)
    }

    /// Replace the body.
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sending {
    NotStarted,
    Fixed(u64),
    Chunked,
    UntilClose,
    /// The head is sent and the body is not allowed on the wire.
    Discard,
    Complete,
}

/// Connection state lent to the handler for one exchange.
struct Core<S> {
    io: Transport<S>,
    config: Arc<ServerConfig>,
    shutdown: CancellationToken,
    opened: Instant,
    body: BodyDecoder,
    /// Body bytes delivered, and time spent waiting for them.
    received: u64,
    waited: Duration,
    /// Longest body the handler accepts.
    limit: Option<u64>,
    version: Version,
    head_only: bool,
    keep_alive: bool,
    /// The client waits for permission before sending its body.
    expect: bool,
    sending: Sending,
    /// The end of the response is the end of the stream.
    until_close: bool,
    /// Response to send if reading the request caused the handler to fail.
    failure: Option<Status>,
    /// The peer can no longer receive a response.
    gone: bool,
    /// Input has no known boundary.
    lost: bool,
    /// When the last response was complete.
    answered: Option<Instant>,
}

impl<S: AsyncRead + AsyncWrite> Core<S> {
    fn new(stream: S, config: Arc<ServerConfig>, shutdown: CancellationToken) -> Self {
        let mut io = Transport::new(stream);
        io.pace.rate = config.min_response_rate;
        Self {
            io,
            body: BodyDecoder::new(Framing::Length(0), config.limits),
            config,
            shutdown,
            opened: ritsu::time::now(),
            received: 0,
            waited: Duration::ZERO,
            limit: None,
            version: Version::Http11,
            head_only: false,
            keep_alive: false,
            expect: false,
            sending: Sending::Complete,
            until_close: false,
            failure: None,
            gone: false,
            lost: false,
            answered: None,
        }
    }

    /// Return None on a clean end between requests.
    async fn next_head(
        &mut self,
        parser: &mut RequestParser,
    ) -> Result<Option<RequestHead>, Error> {
        if self.io.buffered().is_empty() {
            self.io.relax();
            let shutdown = self.shutdown.clone();
            let first = timeout(self.config.idle_timeout, self.io.fill());
            match either(first, shutdown.cancelled()).await {
                Either::Left(Ok(Ok(1..))) => (),
                Either::Left(Ok(_)) => return Ok(None),
                // About to close. Answer a request that has already arrived.
                Either::Left(Err(_)) | Either::Right(()) => {
                    if !matches!(now(|| self.io.fill()).await, Some(Ok(1..))) {
                        return Ok(None);
                    }
                }
            }
        }
        let limit = self.config.header_timeout;
        let head = async {
            loop {
                let (used, head) = parser.parse(self.io.buffered())?;
                self.io.consume(used);
                if head.is_some() {
                    return Ok(head);
                }
                if self.io.fill().await? == 0 {
                    return match parser.is_partial() {
                        true => Err(Error::UnexpectedEof),
                        false => Ok(None),
                    };
                }
            }
        };
        timeout(limit, head)
            .await
            .unwrap_or(Err(Error::Timeout("request head")))
    }

    /// Reset per-request state for this head.
    fn prepare(&mut self, head: &RequestHead) {
        self.body = BodyDecoder::new(head.framing, self.config.limits);
        self.io.pace.restart();
        self.limit = self.config.max_body_bytes;
        self.received = 0;
        self.waited = Duration::ZERO;
        self.version = head.version;
        self.head_only = head.method == Method::Head;
        self.keep_alive = head.wants_keep_alive();
        self.expect = head.version == Version::Http11
            && head.headers.contains("expect")
            && !self.body.is_done();
        self.sending = Sending::NotStarted;
        self.failure = None;
    }

    async fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        if dst.is_empty() {
            return Ok(0);
        }
        self.check_limit()?;
        if self.expect {
            if self.sending != Sending::NotStarted {
                return Err(Error::InvalidState(
                    "the response started before the client could send its body",
                ));
            }
            self.expect = false;
            // A client that already began does not need permission.
            if self.io.buffered().is_empty() {
                encode_interim(&mut self.io.out, Status::CONTINUE);
            }
        }
        // An earlier read may have been dropped while sending permission.
        if self.sending == Sending::NotStarted {
            self.io.resume(self.config.write_timeout).await?;
        }
        let limit = self.body_limit();
        let result = {
            let _clock = Stopwatch::start(&mut self.waited);
            self.io.read_body(&mut self.body, dst, limit).await
        };
        self.received += *result.as_ref().unwrap_or(&0) as u64;
        if let Err(error) = &result {
            match error {
                Error::Parse(error) => self.reject(error.status()),
                Error::Timeout(_) => self.reject(Status::REQUEST_TIMEOUT),
                _ => self.gone = true,
            }
            self.keep_alive = false;
        }
        self.check_limit()?;
        result
    }

    /// Fail if more than the accepted length has arrived or is announced.
    fn check_limit(&mut self) -> Result<(), Error> {
        let length = self
            .received
            .saturating_add(self.body.remaining().unwrap_or(0));
        if self.limit.is_some_and(|limit| length > limit) {
            self.reject(Status::CONTENT_TOO_LARGE);
            return Err(Error::BodyTooLarge);
        }
        Ok(())
    }

    /// Longest wait for the next piece under every configured limit.
    fn body_limit(&self) -> Duration {
        let config = &self.config;
        let rate = match config.min_body_rate {
            Some(rate) => rate.allowance(self.received),
            None => Duration::MAX,
        };
        config
            .body_total_timeout
            .min(rate)
            .saturating_sub(self.waited)
            .min(config.body_timeout)
    }

    /// Choose the response in case the handler gives up on this request.
    fn reject(&mut self, status: Status) {
        self.failure = Some(status);
        self.keep_alive = false;
    }

    /// Whether the connection can survive this exchange, judged when the
    /// response head is written. A handler that starts a streamed response
    /// may still read the request, however long it is.
    fn may_continue(&self, streamed: bool) -> bool {
        let age = ritsu::time::now().saturating_duration_since(self.opened);
        // Nobody knows whether a client still waiting for permission will
        // send its body after seeing a final response.
        self.keep_alive
            && !self.expect
            && !self.shutdown.is_cancelled()
            && age < self.config.max_connection_age
            && (streamed || self.body.remaining().unwrap_or(0) <= self.config.max_drain_bytes)
    }

    /// Queue the response head. No length means a streamed body.
    fn begin(
        &mut self,
        status: Status,
        headers: Headers,
        length: Option<u64>,
        streamed: bool,
    ) -> Result<(), Error> {
        if self.sending != Sending::NotStarted {
            return Err(Error::InvalidState("the response has already started"));
        }
        if status.is_informational() {
            return Err(Error::InvalidState("a response needs a final status"));
        }
        let empty = status.is_bodiless() || status == Status::RESET_CONTENT;
        if empty && length != Some(0) {
            return Err(Error::InvalidState("this status does not allow a body"));
        }
        let mut keep_alive = self.may_continue(streamed);
        let (framing, sending) = match length {
            _ if status.is_bodiless() => (BodyLength::None, Sending::Discard),
            Some(length) => (BodyLength::Fixed(length), Sending::Fixed(length)),
            None if self.version == Version::Http11 => (BodyLength::Chunked, Sending::Chunked),
            None => {
                keep_alive = false;
                (BodyLength::None, Sending::UntilClose)
            }
        };
        let connection = match (keep_alive, self.version) {
            (false, _) => Some("close"),
            (true, Version::Http10) => Some("keep-alive"),
            (true, Version::Http11) => None,
        };
        encode_dated_response(&mut self.io.out, status, &headers, framing, connection)?;
        self.keep_alive = keep_alive;
        self.until_close = sending == Sending::UntilClose;
        self.sending = match self.head_only {
            true => Sending::Discard,
            false => sending,
        };
        Ok(())
    }

    async fn respond(&mut self, response: Response) -> Result<(), Error> {
        let Response {
            status,
            headers,
            body,
        } = response;
        self.begin(status, headers, Some(body.len() as u64), false)?;
        let body = match self.sending {
            Sending::Discard => &[],
            _ => &body[..],
        };
        self.io.send(body, self.config.write_timeout).await?;
        self.sending = Sending::Complete;
        Ok(())
    }

    async fn switch(&mut self, mut headers: Headers, offered: bool) -> Result<(), Error> {
        if self.sending != Sending::NotStarted {
            return Err(Error::InvalidState("the response has already started"));
        }
        if !offered || !self.body.is_done() {
            self.reject(Status::BAD_REQUEST);
            return Err(Error::InvalidState(match offered {
                false => "the client did not offer this protocol",
                true => "the request body has not been read",
            }));
        }
        headers.remove("connection");
        let status = Status::SWITCHING_PROTOCOLS;
        let out = &mut self.io.out;
        encode_response(out, status, &headers, BodyLength::None, Some("Upgrade"))?;
        self.sending = Sending::UntilClose;
        self.until_close = true;
        self.keep_alive = false;
        self.io.flush(self.config.write_timeout).await
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        let limit = self.config.write_timeout;
        match &mut self.sending {
            Sending::NotStarted => Err(Error::InvalidState("the response has not started")),
            Sending::Complete => Err(Error::InvalidState("the response is complete")),
            Sending::Discard => Ok(()),
            Sending::UntilClose => self.io.send(data, limit).await,
            Sending::Chunked => {
                encode_chunk(&mut self.io.out, data);
                self.io.flush(limit).await
            }
            Sending::Fixed(left) => {
                *left = left
                    .checked_sub(data.len() as u64)
                    .ok_or(Error::InvalidState("the body exceeds its length"))?;
                self.io.send(data, limit).await
            }
        }
    }

    async fn finish(&mut self, trailers: &Headers) -> Result<(), Error> {
        match self.sending {
            Sending::NotStarted => {
                return Err(Error::InvalidState("the response has not started"));
            }
            Sending::Fixed(1..) => {
                return Err(Error::InvalidState("the body is shorter than its length"));
            }
            Sending::Chunked => {
                encode_last_chunk(&mut self.io.out, trailers)?;
                self.io.flush(self.config.write_timeout).await?;
            }
            Sending::Fixed(0) | Sending::UntilClose | Sending::Discard | Sending::Complete => (),
        }
        self.sending = Sending::Complete;
        Ok(())
    }

    /// Conclude an exchange. Returns true if another request may follow, or
    /// a failure that the handler has not seen.
    async fn conclude(&mut self, clean: bool) -> Result<bool, (Stage, Error)> {
        if self.sending == Sending::NotStarted {
            let status = self.failure.unwrap_or(Status::INTERNAL_SERVER_ERROR);
            self.refuse(status).await;
        } else if clean {
            // Any failure leaves the response visibly truncated.
            if let Err(error) = self.finish(&Headers::new()).await {
                let stage = match error {
                    Error::InvalidState(_) if !self.io.is_broken() => Stage::Handler,
                    _ => Stage::Response,
                };
                return Err((stage, error));
            }
        }
        if self.gone || self.io.is_broken() || self.sending != Sending::Complete {
            return Ok(false);
        }
        self.answered = Some(Instant::now());
        let mut result = Ok(false);
        if clean && self.keep_alive {
            match self.drain().await {
                Ok(true) => return Ok(true),
                Err(error @ Error::Parse(_)) => {
                    self.lost = true;
                    result = Err((Stage::Body, error));
                }
                // The response is complete, so the client lost nothing.
                Ok(false) | Err(_) => (),
            }
        }
        self.close(self.config.drain_timeout).await;
        result
    }

    /// Send an error response that ends the connection, if still possible.
    async fn refuse(&mut self, status: Status) {
        self.keep_alive = false;
        if !self.gone && !self.io.is_broken() {
            let _ = self.respond(Response::text(status, status.reason())).await;
        }
    }

    /// Discard the rest of the request body within the configured bounds.
    async fn drain(&mut self) -> Result<bool, Error> {
        let mut left = self.config.max_drain_bytes;
        let drained = timeout(self.config.drain_timeout, async {
            loop {
                let (used, event) = self.body.decode(self.io.buffered(), usize::MAX)?;
                let size = match event {
                    BodyEvent::End => {
                        self.io.consume(used);
                        return Ok(true);
                    }
                    BodyEvent::Data(data) => data.len() as u64,
                    BodyEvent::NeedInput => 0,
                };
                let more = event == BodyEvent::NeedInput;
                self.io.consume(used);
                match left.checked_sub(size) {
                    Some(rest) => left = rest,
                    None => return Ok(false),
                }
                if more && self.io.fill().await? == 0 {
                    return Ok::<_, Error>(false);
                }
            }
        });
        drained.await.unwrap_or(Ok(false))
    }

    /// End the connection after complete output. Closing a socket with
    /// unread input, or input that arrives soon after, resets it, which can
    /// destroy a response the peer is still reading. So announce the end of
    /// the output and discard input until the peer closes too, for a
    /// bounded time.
    ///
    /// A stream without a half close tells the peer nothing until it is
    /// dropped. It is dropped at once, unless input is known to be unread and
    /// the response has its own end.
    async fn close(&mut self, linger: Duration) {
        let half_closed = match self.io.close_write(self.config.write_timeout).await {
            Ok(half_closed) => half_closed,
            Err(_) => return,
        };
        let unread = !self.body.is_done() || !self.io.buffered().is_empty() || self.lost;
        if half_closed || (unread && !self.until_close) {
            self.io.discard_input(linger).await;
        }
    }

    /// End a connection between requests. Its last response has had some
    /// time to arrive, so only the rest of the drain timeout is left. That
    /// is nothing for a connection that has been idle longer.
    ///
    /// A request still on its way is lost, as with every HTTP/1.1 server. Its
    /// client sees the connection end without any byte of a response, which
    /// permits repeating an idempotent request.
    async fn close_idle(&mut self) {
        let limit = self.config.drain_timeout;
        let linger = self.answered.map_or(Duration::ZERO, |answered| {
            limit.saturating_sub(answered.elapsed())
        });
        self.close(linger).await;
    }
}

enum Slot<S> {
    Lent,
    Returned(Box<Core<S>>),
    /// The stream left HTTP and will not come back.
    Taken,
}

/// Where a finished exchange leaves the connection state.
struct Desk<S> {
    core: Mutex<Slot<S>>,
    returned: Notify,
}
impl<S> Desk<S> {
    fn settle(&self, slot: Slot<S>) {
        *self.core.lock().unwrap() = slot;
        self.returned.notify_one();
    }

    /// Wait for the exchange to end. None if it took the stream.
    async fn collect(&self) -> Option<Box<Core<S>>> {
        loop {
            let slot = std::mem::replace(&mut *self.core.lock().unwrap(), Slot::Lent);
            match slot {
                Slot::Returned(core) => return Some(core),
                Slot::Taken => return None,
                Slot::Lent => (),
            }
            self.returned.notified().await;
        }
    }
}

/// A request together with the right to answer it.
///
/// The connection waits until the exchange is dropped, then sends any
/// missing end of the response and continues with the next request. Reads
/// and writes may alternate freely, so a handler can stream a response
/// while it consumes the request.
///
/// An exchange moved to another task stays open after the handler returns.
/// The connection waits for it, but neither the grace period of a server nor
/// dropping the connection future can end it. Bound such a task yourself.
///
/// Dropping a pending read keeps the exchange usable. Dropping a pending
/// write leaves an unknown prefix on the wire, so later writes fail and the
/// connection closes.
pub struct Exchange<S> {
    core: Option<Box<Core<S>>>,
    desk: Arc<Desk<S>>,
    head: RequestHead,
    peer: Option<SocketAddr>,
}

impl<S> Drop for Exchange<S> {
    fn drop(&mut self) {
        if let Some(core) = self.core.take() {
            self.desk.settle(Slot::Returned(core));
        }
    }
}

impl<S: AsyncRead + AsyncWrite> Exchange<S> {
    fn core(&mut self) -> &mut Core<S> {
        self.core.as_mut().expect("present until drop")
    }

    /// The request line and header fields.
    pub fn request(&self) -> &RequestHead {
        &self.head
    }

    /// Address of the client, if the server was told.
    pub fn peer(&self) -> Option<SocketAddr> {
        self.peer
    }

    /// Cancelled when the server begins to shut down. Long responses should
    /// observe it and finish early.
    pub fn shutdown_token(&self) -> CancellationToken {
        let core = self.core.as_ref().expect("present until drop");
        core.shutdown.clone()
    }

    /// Close the connection after this exchange. Announced to the client if
    /// called before the response starts.
    pub fn close(&mut self) {
        self.core().keep_alive = false;
    }

    /// Accept at most this many body bytes in total, instead of
    /// [ServerConfig::max_body_bytes]. This can lower or raise the limit, and
    /// applies to this request only. A read that finds a longer body fails with
    /// [Error::BodyTooLarge], before any byte if the length is announced. If
    /// the handler then gives up, the client gets 413. The time for the body
    /// stays [ServerConfig::body_total_timeout].
    pub fn limit_body(&mut self, bytes: u64) {
        self.core().limit = Some(bytes);
    }

    /// Read a piece of the request body. Zero means the end, or an empty
    /// destination. The first read permits a client waiting for
    /// `100 Continue` to send its body.
    pub async fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        self.core().read(dst).await
    }

    /// Read the rest of the request body into memory. A longer body fails
    /// with [Error::BodyTooLarge], before any read if its length is known. So
    /// does one beyond [ServerConfig::max_body_bytes] or
    /// [limit_body](Self::limit_body), whichever applies.
    /// Cancellation loses the bytes already read.
    pub async fn read_to_end(&mut self, limit: usize) -> Result<Vec<u8>, Error> {
        let core = self.core();
        let mut body = Vec::new();
        let known = core.body.remaining().unwrap_or(0);
        let mut fits = known <= limit as u64;
        let mut piece = [0; 4096];
        while fits {
            let count = core.read(&mut piece).await?;
            if count == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&piece[..count]);
            fits = body.len() <= limit;
        }
        core.reject(Status::CONTENT_TOO_LARGE);
        Err(Error::BodyTooLarge)
    }

    /// Trailer fields, once a chunked request body has been read to its end.
    pub fn trailers(&self) -> Option<&Headers> {
        self.core.as_ref()?.body.trailers()
    }

    /// Send a complete response. The body is omitted for HEAD, keeping its
    /// Content-Length. An invalid response fails without sending anything,
    /// so another one can replace it.
    pub async fn respond(&mut self, response: Response) -> Result<(), Error> {
        self.core().respond(response).await
    }

    /// Send a response head, then continue with [write](Self::write) and
    /// [finish](Self::finish). A known length must match exactly. Without
    /// one, the body is chunked, or delimited by closing for HTTP/1.0.
    pub async fn start(
        &mut self,
        status: Status,
        headers: Headers,
        length: Option<u64>,
    ) -> Result<(), Error> {
        let core = self.core();
        core.begin(status, headers, length, true)?;
        core.io.flush(core.config.write_timeout).await
    }

    /// Send a piece of the response body. It is ignored for HEAD.
    pub async fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.core().write(data).await
    }

    /// Complete a started response. Returning Ok from the handler does the
    /// same. Returning an error instead leaves the response truncated and
    /// closes the connection.
    pub async fn finish(&mut self) -> Result<(), Error> {
        self.core().finish(&Headers::new()).await
    }

    /// Answer 101 and take the stream out of HTTP.
    ///
    /// The headers must contain one Upgrade field naming a protocol that the
    /// client offered. A Connection field is replaced. This suits the header
    /// list of a separate handshake implementation, which can read its input
    /// from [request](Self::request).
    ///
    /// The request body must have been read to its end. If the switch is not
    /// possible, nothing is sent and dropping this exchange answers with 400.
    /// Dropping the future after that point closes the connection.
    ///
    /// The connection still counts as active until the handler returns. It
    /// is not closed by a graceful shutdown, so observe
    /// [shutdown_token](Self::shutdown_token), obtained beforehand.
    pub async fn upgrade(mut self, headers: Headers) -> Result<Upgraded<S>, Error> {
        let protocol = headers.get_only("upgrade");
        let offered = protocol.is_some_and(|protocol| self.head.offers_upgrade(protocol));
        self.core().switch(headers, offered).await?;
        let core = self.core.take().expect("present until drop");
        let upgraded = Upgraded::new(core.io.into_parts());
        self.desk.settle(Slot::Taken);
        Ok(upgraded)
    }

    /// As [finish](Self::finish), with trailer fields. They are omitted if
    /// the response is not chunked.
    pub async fn finish_with_trailers(&mut self, trailers: &Headers) -> Result<(), Error> {
        self.core().finish(trailers).await
    }
}

/// A connection ready to serve requests.
///
/// The stream must tolerate a dropped pending read, as Ritsu sockets do. It
/// is flushed after each piece of a response. After a complete response it is
/// closed with [close_write](AsyncWrite::close_write), which for TLS proves
/// that nothing was cut off. A truncated response ends without it.
pub struct ServerConnection<S> {
    core: Box<Core<S>>,
    peer: Option<SocketAddr>,
    monitor: Monitor,
}

impl<S: AsyncRead + AsyncWrite> ServerConnection<S> {
    /// Wrap an accepted stream.
    pub fn new(stream: S, config: ServerConfig) -> Self {
        Self::shared(stream, Arc::new(config))
    }

    /// Connections of one server share its configuration.
    pub(crate) fn shared(stream: S, config: Arc<ServerConfig>) -> Self {
        Self {
            core: Box::new(Core::new(stream, config, CancellationToken::new())),
            peer: None,
            monitor: Monitor::new(),
        }
    }

    /// Count the requests of this connection here. Without [serve](crate::serve),
    /// connections and failures are left to the caller.
    pub fn monitor(mut self, monitor: Monitor) -> Self {
        self.monitor = monitor;
        self
    }

    /// Report this address from [Exchange::peer].
    pub fn peer(mut self, peer: SocketAddr) -> Self {
        self.peer = Some(peer);
        self
    }

    /// Stop gracefully once this token is cancelled. A request in
    /// progress, or one that has already arrived, is answered first. An idle
    /// connection closes, after what is left of
    /// [drain_timeout](ServerConfig::drain_timeout) since its last response.
    pub fn shutdown(mut self, token: CancellationToken) -> Self {
        self.core.shutdown = token;
        self
    }

    /// Serve requests until the connection ends.
    ///
    /// A handler that fails or panics before responding causes an error
    /// response. Its status is the one matching the last failed read of the
    /// request body, such as 413 after [Error::BodyTooLarge], 408 after a
    /// timeout or 400 after malformed chunks. In all other cases it is 500,
    /// whatever error the handler returns. The error itself is not sent.
    /// Either way the connection then closes and the failure is returned
    /// here. Dropping this future drops the running handler and
    /// closes the stream without completing a response.
    pub async fn run<H, F>(self, handler: &H) -> Result<(), Error>
    where
        H: Fn(Exchange<S>) -> F,
        F: Future<Output = Result<(), Error>>,
    {
        self.run_staged(handler).await.map_err(|(_, error)| error)
    }

    /// As [run](Self::run), also telling which part failed.
    pub async fn run_staged<H, F>(self, handler: &H) -> Result<(), (Stage, Error)>
    where
        H: Fn(Exchange<S>) -> F,
        F: Future<Output = Result<(), Error>>,
    {
        let Self {
            mut core,
            peer,
            monitor,
        } = self;
        let mut parser = RequestParser::new(core.config.limits);
        let desk = Arc::new(Desk {
            core: Mutex::new(Slot::Lent),
            returned: Notify::new(),
        });
        loop {
            let head = match core.next_head(&mut parser).await {
                Ok(Some(head)) => head,
                Ok(None) => {
                    core.close_idle().await;
                    return Ok(());
                }
                Err(error) => {
                    let status = match &error {
                        Error::Parse(error) => ParseError::status(*error),
                        Error::Timeout(_) => Status::REQUEST_TIMEOUT,
                        _ => return Err((Stage::Head, error)),
                    };
                    core.sending = Sending::NotStarted;
                    core.head_only = false;
                    core.lost = true;
                    core.failure = Some(status);
                    let _ = core.conclude(false).await;
                    return Err((Stage::Head, error));
                }
            };
            core.prepare(&head);
            let unknown = |value: &[u8]| !value.eq_ignore_ascii_case(b"100-continue");
            let refusal = if head.method == Method::Connect {
                // Bytes after CONNECT could be tunnel data.
                core.lost = true;
                Some((Status::NOT_IMPLEMENTED, "CONNECT"))
            } else if core.expect && head.headers.get_all("expect").any(unknown) {
                Some((Status::EXPECTATION_FAILED, "expectation"))
            } else {
                None
            };
            if let Some((status, what)) = refusal {
                core.failure = Some(status);
                let _ = core.conclude(false).await;
                return Err((Stage::Head, Error::Unsupported(what)));
            }
            let request = monitor.request();
            let exchange = Exchange {
                core: Some(core),
                desk: desk.clone(),
                head,
                peer,
            };
            let outcome = guarded(|| async { handler(exchange).await }).await;
            let returned = desk.collect().await;
            let failure = match outcome {
                Some(Ok(())) => None,
                Some(Err(error)) => Some(error),
                None => Some(Error::HandlerPanicked),
            };
            let Some(returned) = returned else {
                return failure.map_or(Ok(()), |error| Err((Stage::Handler, error)));
            };
            core = returned;
            drop(request);
            if let Some(error) = failure {
                let stage = match error {
                    Error::HandlerPanicked => Stage::Handler,
                    _ if core.io.is_broken() => Stage::Response,
                    _ if core.gone || core.failure.is_some() => Stage::Body,
                    _ => Stage::Handler,
                };
                let _ = core.conclude(false).await;
                return Err((stage, error));
            }
            if !core.conclude(true).await? {
                return Ok(());
            }
        }
    }
}
