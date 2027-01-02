//! One server connection. Requests are handled strictly in order.
use crate::Phase;
use crate::{
    handlers::Registered,
    monitor::{Monitor, Stage},
    proto::{
        encode_chunk, encode_interim, encode_last_chunk, encode_response, BodyDecoder, BodyLength,
        Framing, Headers, InvalidHeader, Limits, Method, ParseError, RequestHead, RequestParser,
        Status, Version,
    },
    transport::{attempt, guarded, Stopwatch, Transport},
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
    /// HTTP/1 parser limits. The HTTP/2 codec has separate fixed limits.
    pub limits: Limits,
    // Set on the copy of the accept loop alone, so that its connections register
    // their handlers. A flag of the connection would cost every connection bytes.
    pub(crate) listed: bool,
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
    /// A lone CR is subject to this limit. If the next read completes only
    /// a skipped empty line, the connection returns to the idle wait.
    /// In HTTP/2 this can shorten the 10 s field block deadline from the
    /// first complete HEADERS frame, not the separate per-frame deadline.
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
    /// [max_body_bytes](Self::max_body_bytes) at 14 kbit/s. A read already
    /// running when the total is reached may finish within one cooperative
    /// budget of ready input. A later read does not touch the transport, but
    /// data and terminal framing already buffered can still be consumed.
    ///
    /// Raise it together with the size limit. 1 GiB within 10 minutes needs
    /// about 14.3 Mbit/s. [Duration::MAX] disables only this total. The limit for
    /// each wait and [min_body_rate](Self::min_body_rate) still apply.
    /// HTTP/2 also caps the whole stream at 300 s, independent of this limit.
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
            listed: false,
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

    /// A response with `Content-Type: application/json` and an already encoded body.
    ///
    /// This does not serialize or validate the bytes.
    pub fn json_bytes(status: Status, body: impl Into<Vec<u8>>) -> Self {
        Self::new(status)
            .header("Content-Type", "application/json")
            .expect("fixed JSON content type is valid")
            .body(body)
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

use crate::server_steps::{self as steps, Route, Sending, Slot, Write};
#[path = "server_wait.rs"]
pub(crate) mod wait;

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
    /// A failed body cannot be read again or expose its trailers.
    body_failed: bool,
    /// A read beyond the limit has lost its bytes.
    overrun: bool,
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
            body_failed: false,
            overrun: false,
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
        mut permit: wait::Head,
        parser: &mut RequestParser,
    ) -> Result<Option<(RequestHead, wait::Parsed)>, Error> {
        loop {
            if self.io.buffered().is_empty() {
                self.io.relax();
                let shutdown = self.shutdown.clone();
                let first = timeout(wait::idle(&permit, &self.config), self.io.fill());
                let input = match either(first, shutdown.cancelled()).await {
                    Either::Left(Ok(input)) => Some(input),
                    Either::Left(Err(_)) => return Ok(None),
                    Either::Right(()) => None,
                };
                match wait::arrival(input) {
                    wait::Arrival::Scan => (),
                    wait::Arrival::Close => return Ok(None),
                    // On shutdown, answer a request that has already arrived.
                    wait::Arrival::Probe => {
                        let last = attempt(Duration::ZERO, || self.io.fill()).await;
                        if !matches!(wait::arrival(last), wait::Arrival::Scan) {
                            return Ok(None);
                        }
                    }
                }
            }
            let mut head = self.parse_head(parser)?;
            if head.is_none() && !parser.is_partial() {
                continue;
            }
            let (limit, scan) = wait::scan(permit, &self.config);
            let result = if head.is_some() {
                Ok(Ok(head))
            } else {
                timeout(limit, async {
                    while wait::refill(&head, parser.is_partial()) {
                        if self.io.fill().await? == 0 {
                            return Err(Error::UnexpectedEof);
                        }
                        head = self.parse_head(parser)?;
                    }
                    Ok(head)
                })
                .await
            };
            match wait::scanned(scan, result, Error::Timeout(Phase::RequestHead))? {
                wait::Scanned::Idle(next) => permit = next,
                wait::Scanned::Parsed(head, parsed) => return Ok(Some((head, parsed))),
            }
        }
    }

    fn parse_head(&mut self, parser: &mut RequestParser) -> Result<Option<RequestHead>, Error> {
        let (used, head) = parser.parse(self.io.buffered())?;
        self.io.consume(used);
        Ok(head)
    }

    /// Reset per-request state for this head.
    fn prepare(&mut self, head: &RequestHead) {
        self.body = BodyDecoder::new(head.framing, self.config.limits);
        self.io.pace.restart();
        self.limit = self.config.max_body_bytes;
        self.received = 0;
        self.waited = Duration::ZERO;
        self.body_failed = false;
        self.overrun = false;
        self.version = head.version;
        self.head_only = head.method == Method::Head;
        self.keep_alive = head.wants_keep_alive();
        self.expect = head.version == Version::Http11
            && !self.body.is_done()
            && head.headers.contains("expect");
        self.sending = Sending::NotStarted;
        self.failure = None;
    }

    fn check_body(&self) -> Result<(), Error> {
        if self.overrun {
            return Err(Error::BodyTooLarge);
        }
        if self.body_failed {
            return Err(Error::InvalidState("the request body has failed"));
        }
        Ok(())
    }

    async fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        self.check_body()?;
        if dst.is_empty() {
            return Ok(0);
        }
        self.check_limit(0)?;
        let result = self.read_piece(dst).await;
        self.body_failed |= result.is_err();
        let count = result?;
        self.check_limit(count as u64)?;
        Ok(count)
    }

    async fn read_piece(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        if self
            .sending
            .permission(&mut self.expect, self.io.buffered().is_empty())
            .map_err(Error::InvalidState)?
        {
            encode_interim(&mut self.io.out, Status::CONTINUE);
        }
        // An earlier read may have been dropped while sending permission.
        if self.sending == Sending::NotStarted {
            self.io.resume(wait::write(&self.config)).await?;
        }
        let rate = self
            .config
            .min_body_rate
            .map_or(Duration::MAX, |rate| rate.allowance(self.received));
        // Expiry stops refills, not delivery of bytes already received.
        let spent = self.waited >= self.config.body_total_timeout.min(rate)
            && (self.received != 0 || !self.waited.is_zero());
        let result = if spent {
            self.io
                .take_body(&mut self.body, dst)
                .and_then(|piece| piece.ok_or(Error::Timeout(Phase::Body)))
        } else {
            let limit = wait::body(&self.config, rate, self.waited);
            let _clock = Stopwatch::start(&mut self.waited);
            self.io.read_body(&mut self.body, dst, limit).await
        };
        if let Err(error) = &result {
            match error {
                Error::Parse(error) => self.reject(error.status()),
                Error::Timeout(_) => self.reject(Status::REQUEST_TIMEOUT),
                _ => self.gone = true,
            }
            self.keep_alive = false;
        }
        result
    }

    /// Fail if more than the accepted length has arrived or is announced.
    fn check_limit(&mut self, added: u64) -> Result<(), Error> {
        let fits = steps::account(
            &mut self.received,
            added,
            self.body.remaining().unwrap_or(0),
            self.limit,
        );
        if !fits {
            self.overrun = added > 0;
            self.reject(Status::CONTENT_TOO_LARGE);
            return Err(Error::BodyTooLarge);
        }
        Ok(())
    }

    /// Choose the response in case the handler gives up on this request.
    fn reject(&mut self, status: Status) {
        steps::reject(&mut self.failure, &mut self.keep_alive, status);
    }

    /// Whether the connection can survive this exchange, judged when the
    /// response head is written. A handler that starts a streamed response
    /// may still read the request, however long it is.
    fn may_continue(&self, streamed: bool) -> bool {
        let age = ritsu::time::now().saturating_duration_since(self.opened);
        // Nobody knows whether a client still waiting for permission will
        // send its body after seeing a final response.
        steps::eligible(
            self.keep_alive,
            self.expect,
            self.shutdown.is_cancelled(),
            age < self.config.max_connection_age,
            streamed,
            self.body.remaining().unwrap_or(0),
            self.config.max_drain_bytes,
        )
    }

    /// Queue the response head. No length means a streamed body.
    fn begin(
        &mut self,
        status: Status,
        headers: Headers,
        length: Option<u64>,
        streamed: bool,
    ) -> Result<(), Error> {
        let sending = self
            .sending
            .plan(status.code(), length, self.version == Version::Http11)
            .map_err(Error::InvalidState)?;
        let keep_alive = self.may_continue(streamed) && sending != Sending::UntilClose;
        let framing = match sending {
            Sending::Fixed(n) => BodyLength::Fixed(n),
            Sending::Chunked => BodyLength::Chunked,
            _ => BodyLength::None,
        };
        let connection = match (keep_alive, self.version) {
            (false, _) => Some("close"),
            (true, Version::Http10) => Some("keep-alive"),
            (true, Version::Http11) => None,
        };
        encode_dated_response(&mut self.io.out, status, &headers, framing, connection)?;
        self.keep_alive = keep_alive;
        self.until_close = sending == Sending::UntilClose;
        self.sending = sending.payload(self.head_only);
        Ok(())
    }

    async fn respond(&mut self, response: Response) -> Result<(), Error> {
        let Response {
            status,
            headers,
            body,
        } = response;
        self.begin(status, headers, Some(body.len() as u64), false)?;
        let body = match *self.body_output()? {
            Sending::Discard => &[],
            _ => &body[..],
        };
        self.io.send(body, wait::write(&self.config)).await?;
        self.sending = Sending::Complete;
        Ok(())
    }

    async fn switch(&mut self, mut headers: Headers, offered: bool) -> Result<(), Error> {
        let sending = self
            .sending
            .switch(offered, self.body.is_done())
            .map_err(|reason| {
                if self.sending == Sending::NotStarted {
                    self.reject(Status::BAD_REQUEST);
                }
                Error::InvalidState(reason)
            })?;
        headers.remove("connection");
        let status = Status::SWITCHING_PROTOCOLS;
        let out = &mut self.io.out;
        encode_response(out, status, &headers, BodyLength::None, Some("Upgrade"))?;
        self.sending = sending;
        self.until_close = true;
        self.keep_alive = false;
        self.io.flush(wait::write(&self.config)).await
    }

    // The framing state can already reflect bytes that did not reach the wire.
    fn body_output(&mut self) -> Result<&mut Sending, Error> {
        if self.io.is_broken() {
            return Err(Error::InvalidState("an earlier write was interrupted"));
        }
        Ok(&mut self.sending)
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        let limit = wait::write(&self.config);
        match self
            .body_output()?
            .debit(data.len() as u64)
            .map_err(Error::InvalidState)?
        {
            Write::Skip => Ok(()),
            Write::Raw => self.io.send(data, limit).await,
            Write::Chunk => {
                encode_chunk(&mut self.io.out, data);
                self.io.flush(limit).await
            }
        }
    }

    async fn finish(&mut self, trailers: &Headers) -> Result<(), Error> {
        if self.body_output()?.finish().map_err(Error::InvalidState)? {
            encode_last_chunk(&mut self.io.out, trailers)?;
            self.io.flush(wait::write(&self.config)).await?;
        }
        self.sending = Sending::Complete;
        Ok(())
    }

    /// Return the next head permit only after a clean exchange and drain.
    async fn conclude(
        &mut self,
        clean: Option<wait::Clean>,
    ) -> Result<Option<wait::Head>, (Stage, Error)> {
        match wait::ending(self.sending, &clean, &mut self.keep_alive) {
            wait::Ending::Refuse => {
                let status = self.failure.unwrap_or(Status::INTERNAL_SERVER_ERROR);
                self.refuse(status).await;
            }
            wait::Ending::Finish => {
                // Any failure leaves the response visibly truncated.
                if let Err(error) = self.finish(&Headers::new()).await {
                    let stage = match error {
                        Error::InvalidState(_) if !self.io.is_broken() => Stage::Handler,
                        _ => Stage::Response,
                    };
                    return Err((stage, error));
                }
            }
            wait::Ending::Leave => (),
        }
        let next = wait::conclude(
            clean,
            self.sending,
            self.gone,
            self.io.is_broken(),
            self.io.is_unflushed(),
            self.keep_alive,
            self.config.max_drain_bytes,
        );
        if matches!(next, wait::After::Stop) {
            return Ok(None);
        }
        self.answered = Some(Instant::now());
        let mut result = Ok(None);
        if let wait::After::Drain(drain, left) = next {
            match self.drain(drain, left).await {
                Ok(Some(head)) => return Ok(Some(head)),
                Err(error @ Error::Parse(_)) => {
                    self.lost = true;
                    result = Err((Stage::Body, error));
                }
                // The response is complete, so the client lost nothing.
                Ok(None) | Err(_) => (),
            }
        }
        self.close(wait::linger(&self.config, Some(Duration::ZERO)))
            .await;
        result
    }

    /// Send an error response that ends the connection, if still possible.
    async fn refuse(&mut self, status: Status) {
        if !self.gone && !self.io.is_broken() {
            let _ = self.respond(Response::text(status, status.reason())).await;
        }
    }

    /// Discard the rest of the request body within the configured bounds.
    async fn drain(
        &mut self,
        drain: wait::Drain,
        mut left: u64,
    ) -> Result<Option<wait::Head>, Error> {
        if self.body.remaining() == Some(0) {
            return Ok(wait::resume(drain, true, self.shutdown.is_cancelled()));
        }
        let drained = timeout(wait::drain_limit(&drain, &self.config), async {
            loop {
                if let Some(reuse) = self.io.drain_body(&mut self.body, &mut left)? {
                    return Ok(reuse);
                }
                if self.io.fill().await? == 0 {
                    return Ok::<_, Error>(false);
                }
            }
        });
        let done = wait::drained(drained.await)?;
        // Shutdown can arrive during a streamed response or the drain.
        Ok(wait::resume(drain, done, self.shutdown.is_cancelled()))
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
        let half_closed = match self
            .io
            .close_write(wait::limit(wait::Wait::Close, &self.config))
            .await
        {
            Ok(half_closed) => half_closed,
            Err(_) => return,
        };
        let unread = !self.body.is_done() || !self.io.buffered().is_empty() || self.lost;
        if wait::discard_after_close(half_closed, unread, self.until_close) {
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
        let linger = wait::linger(
            &self.config,
            self.answered.map(|answered| answered.elapsed()),
        );
        self.close(linger).await;
    }
}

#[test]
fn a_chunk_across_the_counter_limit_cannot_reopen_the_body_budget() {
    struct Chunk;
    impl AsyncRead for Chunk {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> std::io::Result<usize> {
            let chunk = b"2\r\nab\r\n0\r\n\r\n";
            dst[..chunk.len()].copy_from_slice(chunk);
            Ok(chunk.len())
        }
    }
    impl AsyncWrite for Chunk {
        async fn write<'a>(&'a mut self, _: &'a [u8]) -> std::io::Result<usize> {
            unreachable!()
        }
    }
    let mut core = Core::new(Chunk, Arc::default(), CancellationToken::new());
    core.body = BodyDecoder::new(Framing::Chunked, core.config.limits);
    core.limit = Some(u64::MAX);
    core.received = u64::MAX - 1;
    core.keep_alive = true;
    let result = ritsu::LocalExecutor::new().run_until(core.read(&mut [0; 2]));
    assert!(matches!(result, Err(Error::BodyTooLarge)));
    assert!(!core.keep_alive);
}

/// Where a finished exchange leaves the connection state.
struct Desk<S> {
    core: Mutex<Slot<Box<Core<S>>>>,
    returned: Notify,
}
impl<S> Desk<S> {
    fn settle(&self, slot: Slot<Box<Core<S>>>) {
        let waiting = self.core.lock().unwrap().settle(slot);
        if waiting {
            self.returned.notify_one();
        }
    }

    /// Wait for the exchange to end. None if it took the stream.
    async fn collect(&self) -> Option<Box<Core<S>>> {
        loop {
            let slot = self.core.lock().unwrap().collect();
            match slot {
                Slot::Returned(core) => return Some(core),
                Slot::Taken => return None,
                // The same lock armed the handoff; Notify keeps an early signal.
                Slot::Lent | Slot::Waiting => (),
            }
            self.returned.notified().await;
        }
    }
}

#[test]
fn the_desk_signals_only_after_collection_arms_the_handoff() {
    use std::{future::poll_fn, pin::pin, task::Poll};

    let desk = Desk::<()> {
        core: Mutex::new(Slot::Lent),
        returned: Notify::new(),
    };
    desk.settle(Slot::Taken);
    ritsu::LocalExecutor::new().run_until(async {
        {
            let mut signal = pin!(desk.returned.notified());
            poll_fn(|cx| {
                assert!(signal.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
        }
        assert!(desk.collect().await.is_none());

        let mut collect = pin!(desk.collect());
        poll_fn(|cx| {
            assert!(collect.as_mut().poll(cx).is_pending());
            desk.settle(Slot::Taken);
            assert!(matches!(collect.as_mut().poll(cx), Poll::Ready(None)));
            Poll::Ready(())
        })
        .await;
    });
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
    /// The peer of a connection that the accept loop serves. A connection that
    /// a program serves by hand, inside a handler too, has no entry in the
    /// listener's book and must not use the one of the connection around it.
    fn listed_peer(&self) -> Option<SocketAddr> {
        let core = self.core.as_ref()?;
        self.peer.filter(|_| core.config.listed)
    }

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
    /// the handler then gives up, the client gets 413. Without an announced
    /// length that read loses bytes, so raising the limit afterwards does not
    /// help and every later read fails too. The time for the body
    /// stays [ServerConfig::body_total_timeout].
    pub fn limit_body(&mut self, bytes: u64) {
        self.core().limit = Some(bytes);
    }

    /// Read a piece of the request body. Zero means the end, or an empty
    /// destination. The first read permits a client waiting for
    /// `100 Continue` to send its body. A failed body cannot be read again,
    /// except when a known length was rejected without consuming any bytes.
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
        core.check_body()?;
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
        core.overrun = !body.is_empty();
        core.reject(Status::CONTENT_TOO_LARGE);
        Err(Error::BodyTooLarge)
    }

    /// Trailer fields of a complete, undamaged chunked request body.
    pub fn trailers(&self) -> Option<&Headers> {
        let core = self.core.as_ref()?;
        core.check_body().ok()?;
        core.body.trailers()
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
        core.io.flush(wait::write(&core.config)).await
    }

    /// Send a piece of the response body. It is ignored for HEAD, but this
    /// still fails after an interrupted or failed response write.
    pub async fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.core().write(data).await
    }

    /// Complete a started response. Returning Ok from the handler does the
    /// same. This fails after a cancelled or failed output operation, even
    /// if the declared length was fully debited. Returning an error instead
    /// leaves the response truncated and closes the connection.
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
    /// The connection still counts as active until the handler returns, and its
    /// socket keeps its place in a listening server until it is closed. It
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
        let mut permit = wait::first();
        loop {
            let (head, parsed) = match core.next_head(permit, &mut parser).await {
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
                    let _ = core.conclude(None).await;
                    return Err((Stage::Head, error));
                }
            };
            core.prepare(&head);
            let unknown = |value: &[u8]| !value.eq_ignore_ascii_case(b"100-continue");
            let connect = head.method == Method::Connect;
            let unknown = !connect && core.expect && head.headers.get_all("expect").any(unknown);
            let handling = match wait::dispatch(parsed, connect, unknown) {
                Ok(handling) => handling,
                Err(refusal) => {
                    let (status, what) = match refusal {
                        Route::Connect => {
                            // Bytes after CONNECT could be tunnel data.
                            core.lost = true;
                            (Status::NOT_IMPLEMENTED, "CONNECT")
                        }
                        Route::Unsupported => (Status::EXPECTATION_FAILED, "expectation"),
                    };
                    core.failure = Some(status);
                    let _ = core.conclude(None).await;
                    return Err((Stage::Head, Error::Unsupported(what)));
                }
            };
            let request = monitor.request();
            let exchange = Exchange {
                core: Some(core),
                desk: desk.clone(),
                head,
                peer,
            };
            // Before the next wait, so that the connection does not keep the outcome too.
            let failure = steps::failure(
                guarded(|| async {
                    // Refused only once the listener has cut this connection off.
                    let Some(_registered) = Registered::enter(exchange.listed_peer()) else {
                        return Ok(());
                    };
                    handler(exchange).await
                })
                .await,
                Error::HandlerPanicked,
            );
            let returned = desk.collect().await;
            let Some((returned, settled)) = wait::settle(handling, returned) else {
                return failure.map_or(Ok(()), |error| Err((Stage::Handler, error)));
            };
            core = returned;
            drop(request);
            let clean = match wait::complete(settled, failure) {
                Ok(clean) => clean,
                Err(error) => {
                    let stage = match error {
                        Error::HandlerPanicked => Stage::Handler,
                        _ if core.io.is_broken() => Stage::Response,
                        _ if core.gone || core.failure.is_some() => Stage::Body,
                        _ => Stage::Handler,
                    };
                    let _ = core.conclude(None).await;
                    return Err((stage, error));
                }
            };
            let Some(next) = core.conclude(Some(clean)).await? else {
                return Ok(());
            };
            permit = next;
        }
    }
}
