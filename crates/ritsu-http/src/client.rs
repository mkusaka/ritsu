//! One client connection, used for one request at a time.
#[path = "client_steps.rs"]
mod steps;
use crate::{
    body::{Body, Content},
    duplex::{receive, Upload},
    proto::{
        encode_request, response_framing, BodyDecoder, BodyLength, Framing, Headers, Limits,
        Method, ResponseHead, ResponseParser, Status,
    },
    transport::{Look, Transport},
    upgrade::{Upgrade, Upgraded},
    Error,
};
use ritsu::{
    io::{AsyncRead, AsyncWrite},
    time::{now, timeout_at},
};
use std::{
    io,
    time::{Duration, Instant},
};
use steps::{advance, clean, Event, Phase};

use crate::Phase as TimeoutPhase;

/// Informational responses skipped before one final response.
const MAX_INTERIM: usize = 16;

/// Limits for one client connection. Durations too long to represent as a
/// deadline never expire.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ConnectionConfig {
    /// Parser limits.
    pub limits: Limits,
    /// Longest time from the end of the request to the end of the final
    /// response head. No limit applies while the request is being sent.
    pub response_timeout: Duration,
    /// Longest wait for each piece of a response body.
    pub body_timeout: Duration,
    /// Longest time that a blocked write goes without progress. Until the
    /// response head is complete, only output that the stream takes is
    /// progress: a server that reads nothing cannot extend the limit by sending
    /// its head in parts. Each call that reads the response body starts the
    /// limit anew. Waiting for a streamed request body has no limit.
    pub write_stall_timeout: Duration,
}
impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            response_timeout: Duration::from_secs(30),
            body_timeout: Duration::from_secs(30),
            write_stall_timeout: Duration::from_secs(30),
        }
    }
}

/// A connection to one server.
///
/// [send](Self::send) returns the response head. Read its body to the end
/// before sending again. Once a request begins, an error or cancellation of
/// its send makes the connection unusable. A validation error before upload
/// does not itself retire a clean connection. A server can also ask to close.
///
/// The response is received while the request is still being sent. If the
/// head arrives early, the methods reading the body continue the request.
/// Without such a call nothing is sent. A response can also end before the
/// request does. [finish_request](Self::finish_request) then sends the rest,
/// and dropping the connection abandons it.
///
/// # Requirements on the stream
///
/// The stream is not split. While a request is being sent, pending reads and
/// writes are dropped and repeated. A dropped read must not lose input, and a
/// dropped write must not have accepted any bytes. Ritsu sockets behave like
/// this. A stream whose read waits for blocked output cannot profit from
/// concurrent receiving, and can stall if both peers stop reading.
pub struct ClientConnection<S> {
    io: Transport<S>,
    config: ConnectionConfig,
    upload: Upload,
    /// Input was the last direction to move while both were active.
    reading: bool,
    body: BodyDecoder,
    /// The last send got no response, or a failed call took bytes of its body
    /// along. What the decoder still yields would pass for a whole body.
    lost: bool,
    phase: Phase,
}

/// What a request asks of the connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Exchange,
    Upgrade,
    Tunnel,
}

/// An error, and whether the server closed the connection without sending
/// any part of a response.
pub(crate) struct Failed {
    pub error: Error,
    pub unanswered: bool,
}
impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Self {
            error,
            unanswered: false,
        }
    }
}

impl<S: AsyncRead + AsyncWrite> ClientConnection<S> {
    /// Wrap a connected stream.
    pub fn new(stream: S, config: ConnectionConfig) -> Self {
        Self {
            io: Transport::new(stream),
            upload: Upload::default(),
            reading: false,
            body: BodyDecoder::new(Framing::Length(0), config.limits),
            config,
            lost: false,
            phase: Phase::Fresh,
        }
    }

    /// True if another request can be sent now. The server may still have
    /// closed the connection or sent stray bytes in the meantime, which only
    /// [send](Self::send) detects.
    pub fn is_reusable(&self) -> bool {
        // Bytes after a response answer no request. They could otherwise be
        // mistaken for the next response.
        clean(
            self.phase,
            self.upload.is_complete(),
            self.io.is_unflushed(),
            self.body.is_done(),
            self.io.buffered().is_empty(),
        )
    }

    /// Keep little memory while nothing is sent or received.
    pub(crate) fn relax(&mut self) {
        self.io.relax();
    }

    /// Send a request and wait for the head of its final response.
    ///
    /// A used connection is refused without sending anything if the server closed it
    /// or sent more since the last response, or if the stream cannot tell, see
    /// [ritsu::coop::look]. The headers must contain exactly one Host. Length and connection
    /// fields are added here and rejected if present. CONNECT has its own
    /// [method](Self::connect). Informational responses are skipped.
    pub async fn send(
        &mut self,
        method: &Method,
        target: &str,
        headers: &Headers,
        body: impl Into<Body>,
    ) -> Result<ResponseHead, Error> {
        self.check_idle()
            .await?
            .attempt(method, target, headers, body.into())
            .await
            .map_err(|failed| failed.error)
    }
}

impl<S: AsyncRead + AsyncWrite> steps::Checked<&mut ClientConnection<S>> {
    pub(crate) async fn attempt(
        self,
        method: &Method,
        target: &str,
        headers: &Headers,
        body: Body,
    ) -> Result<ResponseHead, Failed> {
        self.connection
            .transact(self.idle, Purpose::Exchange, method, target, headers, body)
            .await
    }
}

impl<S: AsyncRead + AsyncWrite> ClientConnection<S> {
    /// Ask to switch to a protocol named in the Upgrade field of these
    /// headers. The Connection field is added here. An answer of 101 must
    /// name an offered protocol. Dropping the future closes the stream.
    pub async fn upgrade(self, target: &str, headers: &Headers) -> Result<Upgrade<S>, Error> {
        if !headers.contains("upgrade") {
            return Err(Error::InvalidState("the headers offer no protocol"));
        }
        self.leave(Purpose::Upgrade, &Method::Get, target, headers)
            .await
    }

    /// Ask a proxy for a tunnel to this authority, which needs a port. Host
    /// is added if absent. Any 2xx response accepts. Dropping the future
    /// closes the stream.
    pub async fn connect(self, authority: &str, headers: &Headers) -> Result<Upgrade<S>, Error> {
        let mut headers = headers.clone();
        if !headers.contains("host") {
            headers.append("Host", authority)?;
        }
        self.leave(Purpose::Tunnel, &Method::Connect, authority, &headers)
            .await
    }

    async fn leave(
        mut self,
        purpose: Purpose,
        method: &Method,
        target: &str,
        headers: &Headers,
    ) -> Result<Upgrade<S>, Error> {
        let checked = self.check_idle().await?;
        let head = checked
            .connection
            .transact(
                checked.idle,
                purpose,
                method,
                target,
                headers,
                Body::empty(),
            )
            .await
            .map_err(|failed| failed.error)?;
        let accepted = match purpose {
            Purpose::Exchange => false,
            Purpose::Upgrade => head.status == Status::SWITCHING_PROTOCOLS,
            Purpose::Tunnel => (200..300).contains(&head.status.code()),
        };
        if !accepted {
            return Ok(Upgrade::Refused(head, Box::new(self)));
        }
        if purpose == Purpose::Upgrade {
            let chosen = head.headers.get_only("upgrade");
            let offered = chosen.is_some_and(|protocol| headers.has_token("upgrade", protocol));
            if !offered || !head.headers.has_token("connection", "upgrade") {
                return Err(Error::UnexpectedInterim);
            }
        }
        // An early acceptance does not flush any buffered request bytes.
        if !self.upload.is_complete() || self.io.is_unflushed() {
            self.send_rest().await?;
        }
        let stream = Upgraded::new(self.io.into_parts());
        Ok(Upgrade::Accepted(head, stream))
    }

    async fn transact(
        &mut self,
        idle: Option<steps::Idle>,
        purpose: Purpose,
        method: &Method,
        target: &str,
        headers: &Headers,
        body: Body,
    ) -> Result<ResponseHead, Failed> {
        if !steps::ready(self.phase, self.is_reusable(), idle) {
            return Err(Error::InvalidState("the connection cannot be reused").into());
        }
        if *method == Method::Connect && purpose != Purpose::Tunnel {
            return Err(Error::InvalidState("CONNECT needs ClientConnection::connect").into());
        }
        let expects_body = matches!(method, Method::Post | Method::Put | Method::Patch);
        let length = match &body.0 {
            Content::Bytes(bytes) if bytes.is_empty() && !expects_body => BodyLength::None,
            Content::Bytes(bytes) => BodyLength::Fixed(bytes.len() as u64),
            Content::Stream { length, .. } => length.map_or(BodyLength::Chunked, BodyLength::Fixed),
        };
        let connection = (purpose == Purpose::Upgrade).then_some("Upgrade");
        let mut out = Vec::new();
        encode_request(&mut out, method, target, headers, length, connection)
            .map_err(Error::from)?;
        // Restored only by a complete head.
        self.phase = advance(self.phase, Event::Begin);
        self.lost = true;
        self.upload = Upload::new(out, body);
        let mut received = false;
        let head = match self.next_head(purpose, &mut received).await {
            Ok(head) => head,
            Err(error) => {
                let closed = match &error {
                    Error::UnexpectedEof => true,
                    Error::Io(error) => is_closed(error),
                    _ => false,
                };
                let write = self.upload.take_failure().map(|error| {
                    let closed = is_closed(&error);
                    (error.into(), closed)
                });
                let (error, unanswered) = steps::failure((error, closed), write, received);
                return Err(Failed { error, unanswered });
            }
        };
        // A server may answer and close without reading the whole request.
        let framing = response_framing(method, &head).map_err(Error::from)?;
        let keep = head.wants_keep_alive() && framing != Framing::UntilClose;
        self.phase = advance(self.phase, Event::Head(keep));
        self.body = BodyDecoder::new(framing, self.config.limits);
        self.lost = false;
        Ok(head)
    }

    async fn next_head(
        &mut self,
        purpose: Purpose,
        received: &mut bool,
    ) -> Result<ResponseHead, Error> {
        let mut parser = ResponseParser::new(self.config.limits);
        let mut interim = 0;
        self.read_message(
            None,
            self.config.response_timeout,
            TimeoutPhase::ResponseHead,
            |this, _| {
                *received |= !this.io.buffered().is_empty();
                loop {
                    let (used, head) = parser.parse(this.io.buffered())?;
                    this.io.consume(used);
                    let Some(head) = head else { return Ok(None) };
                    if !head.status.is_informational()
                        || (purpose == Purpose::Upgrade
                            && head.status == Status::SWITCHING_PROTOCOLS)
                    {
                        return Ok(Some(head));
                    }
                    interim += 1;
                    if head.status == Status::SWITCHING_PROTOCOLS || interim > MAX_INTERIM {
                        return Err(Error::UnexpectedInterim);
                    }
                }
            },
        )
        .await
    }

    /// Use one deadline for the whole head or body piece once the upload ends.
    async fn read_message<T>(
        &mut self,
        start: Option<Instant>,
        limit: Duration,
        timeout_phase: TimeoutPhase,
        mut parse: impl FnMut(&mut Self, bool) -> Result<Option<T>, Error>,
    ) -> Result<T, Error> {
        // Input that completes no head or body piece does not extend the limit
        // of a stalled upload.
        let mut moved = Some(now());
        loop {
            if let Some(value) = parse(self, false)? {
                return Ok(value);
            }
            if self.upload.ended().is_some() && !self.io.is_unflushed() {
                break;
            }
            match self.receive(true, &mut moved).await? {
                None => break,
                Some(0) => return parse(self, true)?.ok_or(Error::UnexpectedEof),
                Some(_) => (),
            }
        }
        let end = self.upload.ended().unwrap_or_else(now);
        let deadline = start.map_or(end, |start| start.max(end)).checked_add(limit);
        timeout_at(deadline, async {
            loop {
                let eof = self.io.fill().await? == 0;
                if let Some(value) = parse(self, eof)? {
                    return Ok(value);
                }
                if eof {
                    return Err(Error::UnexpectedEof);
                }
            }
        })
        .await
        .unwrap_or(Err(Error::Timeout(timeout_phase)))
    }

    async fn receive(
        &mut self,
        read: bool,
        moved: &mut Option<Instant>,
    ) -> Result<Option<usize>, Error> {
        let limit = self.config.write_stall_timeout;
        let Self {
            io,
            upload,
            reading,
            ..
        } = self;
        receive(io, upload, reading, read, limit, moved).await
    }

    /// Read a piece of the response body. Zero means the end, or an empty
    /// destination. Dropping a pending read loses nothing. Any rest of the
    /// request is sent while waiting, and an error of its stream is returned.
    pub async fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        if dst.is_empty() {
            return Ok(0);
        }
        let result = self.read_body(dst).await;
        if result.is_err() {
            self.phase = advance(self.phase, Event::Fail);
        }
        result
    }

    async fn read_body(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        if self.lost {
            return Err(Error::InvalidState("the response body is not complete"));
        }
        let count = self
            .read_message(
                Some(now()),
                self.config.body_timeout,
                TimeoutPhase::Body,
                |this, eof| {
                    if eof && !this.body.end_input() {
                        return Err(Error::UnexpectedEof);
                    }
                    this.io.take_body(&mut this.body, dst)
                },
            )
            .await?;
        if count == 0 {
            self.upload.check_end().await?;
        }
        Ok(count)
    }

    /// Send the rest of the request after the response has ended early. The
    /// response body must have been read to its end. This only writes; the
    /// peer may have ended its output but still be reading. A disconnect is
    /// noticed on the next write; waiting for the body source has no deadline.
    /// Dropping the future keeps the rest for another call.
    pub async fn finish_request(&mut self) -> Result<(), Error> {
        if self.lost || !self.body.is_done() || !self.io.buffered().is_empty() {
            return Err(Error::InvalidState("the response has not been read"));
        }
        let result = self.send_rest().await;
        if result.is_err() {
            self.phase = advance(self.phase, Event::Fail);
        }
        result
    }

    async fn send_rest(&mut self) -> Result<(), Error> {
        // A peer can finish its output while it continues to read our request.
        self.receive(false, &mut Some(now())).await?;
        match self.upload.take_failure() {
            None => Ok(()),
            Some(error) => Err(error.into()),
        }
    }

    /// Read the rest of the response body into memory. A longer body fails
    /// with [Error::BodyTooLarge]. Cancellation loses the bytes already read.
    /// So does an error after part of the body has arrived, and every later
    /// read then fails too.
    pub async fn read_to_end(&mut self, limit: usize) -> Result<Vec<u8>, Error> {
        let mut body = Vec::new();
        let mut piece = [0; 4096];
        let mut fits = self.body.remaining().unwrap_or(0) <= limit as u64;
        while fits {
            let count = match self.read(&mut piece).await {
                Ok(count) => count,
                Err(error) => {
                    self.lost |= !body.is_empty();
                    return Err(error);
                }
            };
            if count == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&piece[..count]);
            fits = body.len() <= limit;
        }
        self.lost |= !body.is_empty();
        self.phase = advance(self.phase, Event::Fail);
        Err(Error::BodyTooLarge)
    }

    /// Trailer fields, once a chunked body has been read to its end.
    pub fn trailers(&self) -> Option<&Headers> {
        self.body.trailers().filter(|_| !self.lost)
    }

    /// Refuse a used connection that has since closed or received bytes.
    /// Those bytes would otherwise become the answer to the next request.
    pub(crate) async fn check_idle(&mut self) -> Result<steps::Checked<&mut Self>, Error> {
        let reusable = self.is_reusable();
        if !matches!(self.phase, Phase::Answered) || !reusable {
            return Ok(steps::Checked {
                connection: self,
                idle: None,
            });
        }
        let read = self.io.probe().await;
        let checked = steps::observe(
            self.phase,
            reusable,
            self.io.buffered().is_empty(),
            read,
            self,
        );
        if !checked.is_idle() {
            let connection = checked.connection;
            connection.phase = advance(connection.phase, Event::Fail);
            return Err(Error::InvalidState(
                "the idle connection ended or cannot be checked",
            ));
        }
        Ok(checked)
    }
}

fn is_closed(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        BrokenPipe | ConnectionReset | ConnectionAborted | NotConnected
    )
}
