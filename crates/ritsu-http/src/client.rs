//! One client connection, used for one request at a time.
use crate::{
    proto::{
        encode_request, response_framing, BodyDecoder, BodyLength, Framing, Headers, Limits,
        Method, ResponseHead, ResponseParser, Status,
    },
    transport::Transport,
    Error,
};
use ritsu::io::{timeout, AsyncRead, AsyncWrite};
use std::{
    future::{poll_fn, Future},
    io,
    pin::pin,
    task::Poll,
    time::Duration,
};

/// Informational responses skipped before one final response.
const MAX_INTERIM: usize = 16;

/// Limits for one client connection. Durations too long to represent as a
/// deadline never expire.
#[derive(Debug, Clone)]
pub struct ConnectionConfig {
    /// Parser limits.
    pub limits: Limits,
    /// Longest time from the end of the request to the end of the final
    /// response head.
    pub response_timeout: Duration,
    /// Longest wait for each piece of a response body.
    pub body_timeout: Duration,
    /// Longest wait for each partial write to make progress.
    pub write_timeout: Duration,
}
impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            response_timeout: Duration::from_secs(30),
            body_timeout: Duration::from_secs(30),
            write_timeout: Duration::from_secs(30),
        }
    }
}

/// A connection to one server.
///
/// [send](Self::send) returns the response head. Read its body to the end
/// before sending again. The connection becomes unusable after any error,
/// after a cancelled send, and when the server asks to close it.
///
/// The request is written completely before the response is read, because
/// the stream cannot be split. A server that streams a large response while
/// still receiving the request can stall both sides until a timeout.
pub struct ClientConnection<S> {
    io: Transport<S>,
    config: ConnectionConfig,
    body: BodyDecoder,
    open: bool,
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
            body: BodyDecoder::new(Framing::Length(0), config.limits),
            config,
            open: true,
        }
    }

    /// True if another request can be sent now. The server may still have
    /// closed the connection in the meantime.
    pub fn is_reusable(&self) -> bool {
        // Bytes after a response answer no request. They could otherwise be
        // mistaken for the next response.
        self.open && self.body.is_done() && self.io.buffered().is_empty() && !self.io.is_broken()
    }

    /// Send a request and wait for the head of its final response.
    ///
    /// The headers must contain exactly one Host. Length and connection
    /// fields are added here and rejected if present. CONNECT is not
    /// supported. Informational responses are skipped.
    pub async fn send(
        &mut self,
        method: &Method,
        target: &str,
        headers: &Headers,
        body: &[u8],
    ) -> Result<ResponseHead, Error> {
        self.attempt(method, target, headers, body)
            .await
            .map_err(|failed| failed.error)
    }

    pub(crate) async fn attempt(
        &mut self,
        method: &Method,
        target: &str,
        headers: &Headers,
        body: &[u8],
    ) -> Result<ResponseHead, Failed> {
        if !self.is_reusable() {
            return Err(Error::InvalidState("the connection cannot be reused").into());
        }
        if *method == Method::Connect {
            return Err(Error::InvalidState("CONNECT is not supported").into());
        }
        let expects_body = matches!(method, Method::Post | Method::Put | Method::Patch);
        let length = match body {
            [] if !expects_body => BodyLength::None,
            _ => BodyLength::Fixed(body.len() as u64),
        };
        encode_request(&mut self.io.out, method, target, headers, length, None)
            .map_err(Error::from)?;
        // Restored only by a complete head.
        self.open = false;
        let written = match self.io.send(body, self.config.write_timeout).await {
            Err(Error::Io(error)) => Err(error),
            Err(error) => return Err(error.into()),
            Ok(()) => Ok(()),
        };
        // A server may answer and close without reading the whole request.
        let mut received = false;
        let limit = self.config.response_timeout;
        let head = timeout(limit, self.next_head(&mut received))
            .await
            .unwrap_or(Err(Error::Timeout("response head")));
        let head = match (head, written) {
            (Ok(head), written) => {
                self.open = written.is_ok();
                head
            }
            (Err(_), Err(error)) => {
                let unanswered = !received && is_closed(&error);
                let error = error.into();
                return Err(Failed { error, unanswered });
            }
            (Err(error), Ok(())) => {
                let closed = match &error {
                    Error::UnexpectedEof => true,
                    Error::Io(error) => is_closed(error),
                    _ => false,
                };
                let unanswered = !received && closed;
                return Err(Failed { error, unanswered });
            }
        };
        let framing = response_framing(method, &head).map_err(|error| {
            self.open = false;
            Error::from(error)
        })?;
        self.open &= head.wants_keep_alive() && framing != Framing::UntilClose;
        self.body = BodyDecoder::new(framing, self.config.limits);
        Ok(head)
    }

    async fn next_head(&mut self, received: &mut bool) -> Result<ResponseHead, Error> {
        let mut parser = ResponseParser::new(self.config.limits);
        let mut interim = 0;
        loop {
            let (used, head) = parser.parse(self.io.buffered())?;
            self.io.consume(used);
            match head {
                Some(head) if !head.status.is_informational() => return Ok(head),
                Some(head) => {
                    interim += 1;
                    if head.status == Status::SWITCHING_PROTOCOLS || interim > MAX_INTERIM {
                        return Err(Error::UnexpectedInterim);
                    }
                }
                None => {
                    if self.io.fill().await? == 0 {
                        return Err(Error::UnexpectedEof);
                    }
                    *received = true;
                }
            }
        }
    }

    /// Read a piece of the response body. Zero means the end, or an empty
    /// destination. Dropping a pending read loses nothing.
    pub async fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        if dst.is_empty() {
            return Ok(0);
        }
        let limit = self.config.body_timeout;
        let result = self.io.read_body(&mut self.body, dst, limit).await;
        self.open &= result.is_ok();
        result
    }

    /// Read the rest of the response body into memory. A longer body fails
    /// with [Error::BodyTooLarge]. Cancellation loses the bytes already read.
    pub async fn read_to_end(&mut self, limit: usize) -> Result<Vec<u8>, Error> {
        let mut body = Vec::new();
        let mut piece = [0; 4096];
        let mut fits = self.body.remaining().unwrap_or(0) <= limit as u64;
        while fits {
            let count = self.read(&mut piece).await?;
            if count == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&piece[..count]);
            fits = body.len() <= limit;
        }
        self.open = false;
        Err(Error::BodyTooLarge)
    }

    /// Trailer fields, once a chunked body has been read to its end.
    pub fn trailers(&self) -> Option<&Headers> {
        self.body.trailers()
    }

    /// Check an idle connection without waiting. Any input is a close, an
    /// error or data that belongs to no request.
    pub(crate) async fn is_stale(&mut self) -> bool {
        let mut read = pin!(self.io.fill());
        poll_fn(|cx| Poll::Ready(read.as_mut().poll(cx).is_ready())).await
    }
}

fn is_closed(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        BrokenPipe | ConnectionReset | ConnectionAborted | NotConnected
    )
}
