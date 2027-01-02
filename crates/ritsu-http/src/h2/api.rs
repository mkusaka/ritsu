//! Unstable HTTP/1.1 and HTTP/2 server. Requires `unstable-h2`.
//! The setup callback selects one protocol before any HTTP bytes are read.
use crate::{
    h2::{
        driver::{Driver, HeaderPolicy},
        mail::{block, Budget, Endpoint, Piece, Server, CHUNK},
    },
    handlers::ConnectionHandlers,
    proto::{Framing, Headers, Method, Status, Version},
    serve::{accept_loop, prepare},
    transport::{guarded_inline, Stopwatch},
    Error, Exchange, HandlerStream, Response, ServeConfig, ServeReport, ServerConfig,
    ServerConnection, Stage, Upgraded,
};
use ritsu::{
    future::{either, Either},
    io::{AsyncRead, AsyncWrite, PollRead, PollState, PollWrite, TcpListener, TcpStream},
    runtime::Spawner,
    sync::CancellationToken,
    time::{timeout, Monotonic},
};
use ritsu_http_proto::target_path;
use std::{
    future::{poll_fn, Future},
    io,
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

/// HTTP protocol chosen before parsing. No sniffing or HTTP protocol switching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Protocol {
    /// HTTP/1.1 only.
    Http11,
    /// HTTP/2 only (prior knowledge on a cleartext listener).
    H2,
}
impl Protocol {
    /// Use the negotiated TLS protocol. Absent ALPN means HTTP/1.1.
    pub fn alpn(selected: Option<&[u8]>) -> io::Result<Self> {
        match selected {
            Some(b"h2") => Ok(Self::H2),
            Some(b"http/1.1") | None => Ok(Self::Http11),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

// Keep the underlying transport type so an upgrade can take its original halves.
struct Transport<S> {
    io: S,
    _budget: Arc<Budget>,
}
impl<S: PollRead> AsyncRead for Transport<S> {
    async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let mut state = PollState::new();
        poll_fn(|cx| self.io.poll_read(&mut state, cx, dst)).await
    }
}
impl<S: PollWrite> AsyncWrite for Transport<S> {
    async fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        let mut state = PollState::new();
        poll_fn(|cx| self.io.poll_write(&mut state, cx, src)).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        let mut state = PollState::new();
        poll_fn(|cx| self.io.poll_flush(&mut state, cx)).await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        let mut state = PollState::new();
        poll_fn(|cx| self.io.poll_close_write(&mut state, cx)).await
    }
}

/// Borrowed request metadata, without HTTP/1 framing or transport access.
#[non_exhaustive]
pub struct Request<'a> {
    /// Negotiated protocol.
    pub protocol: Protocol,
    /// Request method.
    pub method: &'a Method,
    /// Undecoded request target, including any query.
    pub target: &'a str,
    /// Scheme from an absolute target or `:scheme`, not proof of TLS.
    pub scheme: Option<&'a str>,
    /// Validated Host or HTTP/2 authority.
    pub authority: &'a str,
    /// Regular fields, preserving repetitions.
    pub headers: &'a Headers,
    /// Declared body length, if supplied.
    pub content_length: Option<u64>,
}
impl<'a> Request<'a> {
    /// Undecoded path without the query.
    pub fn path(&self) -> &'a str {
        target_path(self.target)
    }
    /// Undecoded query, if present.
    pub fn query(&self) -> Option<&'a str> {
        self.target.split_once('?').map(|(_, q)| q)
    }
}

enum Side<S> {
    One(Exchange<Transport<S>>),
    Two(Endpoint),
}
/// One request over transport `S`, independent of the negotiated HTTP version.
/// Calls for different HTTP/2 streams may run concurrently.
pub struct RequestExchange<S> {
    side: Side<S>,
    peer: SocketAddr,
    stop: CancellationToken,
    remaining: u64,
    body_wait: Option<(Duration, Duration)>,
    body_failed: bool,
    continued: bool,
    streaming: bool,
    left: Option<u64>,
}
fn failed(_: ()) -> Error {
    Error::InvalidState("HTTP/2 stream closed or command refused")
}
async fn wait_body<T>(
    wait: &mut Option<(Duration, Duration)>,
    read: impl Future<Output = Result<T, ()>>,
) -> Result<T, Error> {
    let Some((total, spent)) = wait else {
        return read.await.map_err(failed);
    };
    let left = total.saturating_sub(*spent);
    let _clock = Stopwatch::start(spent);
    timeout(left, read)
        .await
        .map_err(|_| Error::Timeout("body"))?
        .map_err(failed)
}

impl<S: PollRead + PollWrite> RequestExchange<S> {
    fn new(
        side: Side<S>,
        peer: SocketAddr,
        stop: CancellationToken,
        config: &ServerConfig,
    ) -> Self {
        Self {
            side,
            peer,
            stop,
            remaining: config.max_body_bytes.unwrap_or(u64::MAX),
            // The driver already cuts off any stream by 300 s.
            body_wait: (config.body_total_timeout < Duration::from_secs(300))
                .then_some((config.body_total_timeout, Duration::ZERO)),
            body_failed: false,
            continued: false,
            streaming: false,
            left: None,
        }
    }
    /// Request metadata.
    pub fn request(&self) -> Request<'_> {
        match &self.side {
            Side::One(x) => {
                let r = x.request();
                Request {
                    protocol: Protocol::Http11,
                    method: &r.method,
                    target: &r.target,
                    scheme: ritsu_http_proto::split_absolute(&r.target)
                        .and_then(|_| r.target.split_once(':').map(|(scheme, _)| scheme)),
                    authority: r.headers.get_str("host").unwrap_or_default(),
                    headers: &r.headers,
                    content_length: match r.framing {
                        Framing::Length(n) if r.headers.contains("content-length") => Some(n),
                        _ => None,
                    },
                }
            }
            Side::Two(x) => {
                let r = &x.request;
                Request {
                    protocol: Protocol::H2,
                    method: &r.method,
                    target: r.target(),
                    scheme: Some(r.scheme()),
                    authority: r.authority(),
                    headers: r.headers(),
                    content_length: r.content_length,
                }
            }
        }
    }
    /// Remote TCP address, as in [`Exchange::peer`]. A served exchange always has one.
    pub fn peer(&self) -> Option<SocketAddr> {
        Some(self.peer)
    }
    /// Cancelled when the listener begins draining.
    pub fn shutdown_token(&self) -> CancellationToken {
        self.stop.clone()
    }
    /// Switch an HTTP/1.1 WebSocket request after validating its handshake.
    ///
    /// Use `ritsu_ws::http::accept_request` to validate and construct the
    /// response fields. This is not available over HTTP/2. The original
    /// transport and buffered bytes are returned; HTTP limits no longer
    /// apply. Keep the session inside the handler for server-owned shutdown.
    pub async fn upgrade_websocket(self, headers: Headers) -> Result<Upgraded<S>, Error> {
        let Side::One(x) = self.side else {
            return Err(Error::Unsupported("WebSocket over HTTP/2"));
        };
        if !headers
            .get_only("upgrade")
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
        {
            return Err(Error::InvalidState("expected a WebSocket upgrade response"));
        }
        let (transport, early) = x.upgrade(headers).await?.into_parts();
        Ok(Upgraded::new((transport.io, early)))
    }
    /// Lower the remaining request body allowance.
    pub fn limit_body(&mut self, bytes: u64) {
        self.remaining = self.remaining.min(bytes);
    }
    /// Read a piece. An empty destination consumes nothing. Zero otherwise means EOF.
    /// Once a body read has failed, later reads also fail.
    pub async fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        if dst.is_empty() {
            return self.check_body().map(|()| 0);
        }
        self.prepare_read().await?;
        let cap = self.remaining.min(dst.len() as u64) as usize;
        let mut probe = [0];
        let buf = if cap == 0 {
            &mut probe[..]
        } else {
            &mut dst[..cap]
        };
        let result = match &mut self.side {
            Side::One(x) => x.read(buf).await,
            Side::Two(x) => wait_body(&mut self.body_wait, x.read(buf)).await,
        };
        let n = self.settle_read(result).await?;
        self.continued = true;
        if n > cap {
            return self.too_large().await;
        }
        self.remaining -= n as u64;
        Ok(n)
    }
    /// Take one body chunk. An empty vector means EOF. The caller owns
    /// returned storage; H2 returns credit as with `read`.
    pub async fn read_chunk(&mut self) -> Result<Vec<u8>, Error> {
        if self.remaining >= crate::h2::PAGE as u64 {
            self.prepare_read().await?;
            if let Side::Two(x) = &mut self.side {
                let result = wait_body(&mut self.body_wait, x.read_chunk()).await;
                let chunk = self.settle_read(result).await?;
                self.remaining -= chunk.len() as u64;
                self.continued = true;
                return Ok(chunk);
            }
        }
        let mut chunk = vec![0; crate::h2::PAGE];
        let n = self.read(&mut chunk).await?;
        chunk.truncate(n);
        Ok(chunk)
    }
    fn check_body(&self) -> Result<(), Error> {
        if self.body_failed {
            return Err(Error::InvalidState("the request body has failed"));
        }
        Ok(())
    }
    fn body_result<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        self.body_failed |= result.is_err();
        result
    }
    async fn settle_read<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        let result = self.body_result(result);
        if matches!(result, Err(Error::Timeout("body"))) {
            if let Side::Two(x) = &mut self.side {
                if !x.started {
                    x.respond(Response::new(Status::REQUEST_TIMEOUT), Headers::new())
                        .await
                        .map_err(failed)?;
                }
            }
        }
        result
    }
    async fn prepare_read(&mut self) -> Result<(), Error> {
        self.check_body()?;
        if !self.continued {
            if self
                .request()
                .content_length
                .is_some_and(|n| n > self.remaining)
            {
                return self.too_large().await;
            }
            if let Side::Two(x) = &mut self.side {
                if !x.started && x.request.headers().contains("expect") {
                    let result = x.send(true, false, b"\x08\x03100").await.map_err(failed);
                    self.body_result(result)?;
                    self.continued = true;
                }
            }
        }
        Ok(())
    }
    async fn too_large<T>(&mut self) -> Result<T, Error> {
        self.body_failed = true;
        self.respond(Response::new(Status::CONTENT_TOO_LARGE))
            .await?;
        Err(Error::BodyTooLarge)
    }
    /// Collect up to `limit` bytes. Cancellation loses any prefix already read.
    pub async fn read_to_end(&mut self, limit: usize) -> Result<Vec<u8>, Error> {
        self.limit_body(limit as u64);
        let mut body = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = self.read(&mut buf).await?;
            if n == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&buf[..n]);
        }
    }
    /// Copy the trailers of a complete, undamaged request body.
    pub fn trailers(&self) -> Option<Headers> {
        self.check_body().ok()?;
        match &self.side {
            Side::One(x) => x.trailers().cloned(),
            Side::Two(x) => x.trailers(),
        }
    }
    /// Send a whole response. Do not retry cancelled writes.
    pub async fn respond(&mut self, response: Response) -> Result<(), Error> {
        match &mut self.side {
            Side::One(x) => x.respond(response).await,
            Side::Two(x) => x.respond(response, Headers::new()).await.map_err(failed),
        }
    }
    /// Accept the response head. H2 can return before transmission. Finish explicitly.
    pub async fn start(
        &mut self,
        status: Status,
        headers: Headers,
        length: Option<u64>,
    ) -> Result<(), Error> {
        match &mut self.side {
            Side::One(x) => x.start(status, headers, length).await?,
            Side::Two(x) => {
                if x.started
                    || status.is_informational()
                    || ((status.is_bodiless() || status == Status::RESET_CONTENT)
                        && length != Some(0))
                {
                    return Err(Error::InvalidState("invalid response start"));
                }
                let _charge = x
                    .mail
                    .budget
                    .reserve(2 * CHUNK, false)
                    .ok_or_else(|| failed(()))?;
                let first = block(Some((status, length)), &headers).map_err(failed)?;
                x.started = true;
                x.send(true, false, &first).await.map_err(failed)?;
            }
        }
        self.streaming = true;
        self.left = length;
        Ok(())
    }
    /// Accept a piece in order, waiting for bounded output space. HEAD discards data.
    /// H2 can report a later failure on another send or finish. Never retry a cancelled write.
    pub async fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.write_piece(Piece::Copy(data)).await
    }
    /// Like `write`, but H2 can retain static slices and owned vectors up to
    /// 16 KiB without copying. Larger vectors are copied in bounded pieces.
    pub async fn write_owned(
        &mut self,
        data: std::borrow::Cow<'static, [u8]>,
    ) -> Result<(), Error> {
        self.write_piece(Piece::Keep(data)).await
    }
    async fn write_piece(&mut self, data: Piece<'_>) -> Result<(), Error> {
        if !self.streaming {
            return Err(Error::InvalidState("not streaming"));
        }
        match &mut self.side {
            Side::One(x) => {
                for piece in data.as_ref().chunks(crate::h2::PAGE) {
                    x.write(piece).await?;
                }
            }
            Side::Two(x) if x.request.method != Method::Head => {
                if let Some(left) = &mut self.left {
                    *left = left
                        .checked_sub(data.as_ref().len() as u64)
                        .ok_or(Error::InvalidState("response too long"))?;
                }
                x.body(data, false).await.map_err(failed)?;
            }
            _ => (),
        }
        Ok(())
    }
    /// End a streaming response and wait for the local flush, not peer acknowledgement.
    pub async fn finish(&mut self) -> Result<(), Error> {
        self.finish_with_trailers(&Headers::new()).await
    }
    /// End an unknown-length response with trailers.
    pub async fn finish_with_trailers(&mut self, trailers: &Headers) -> Result<(), Error> {
        let head = self.request().method == &Method::Head;
        if !self.streaming || (!trailers.is_empty() && (head || self.left.is_some())) {
            return Err(Error::InvalidState("invalid response finish"));
        }
        match &mut self.side {
            Side::One(x) => x.finish_with_trailers(trailers).await?,
            Side::Two(x) => {
                if !head && self.left.is_some_and(|n| n != 0) {
                    return Err(Error::InvalidState("response too short"));
                }
                if trailers.is_empty() {
                    x.send(false, true, &[]).await.map_err(failed)?;
                } else {
                    let _charge = x
                        .mail
                        .budget
                        .reserve(2 * CHUNK, false)
                        .ok_or_else(|| failed(()))?;
                    let last = block(None, trailers).map_err(failed)?;
                    x.send(true, true, &last).await.map_err(failed)?;
                }
            }
        }
        self.streaming = false;
        Ok(())
    }
}

/// Serve one listener. Return the transport and its selected protocol from `setup`.
/// Use [`Protocol::alpn`] after TLS, or choose one fixed cleartext protocol.
/// Shutdown and setup deadlines follow [`crate::serve_with`].
pub async fn serve_requests<W, G, S, H, F>(
    listener: TcpListener,
    spawner: Spawner,
    config: ServeConfig,
    shutdown: CancellationToken,
    setup: W,
    handler: H,
) -> io::Result<ServeReport>
where
    W: Fn(TcpStream) -> G + Send + Sync + 'static,
    G: Future<Output = io::Result<(S, Protocol)>> + Send + 'static,
    S: PollRead + PollWrite + 'static,
    H: Fn(RequestExchange<S>) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), Error>> + Send + 'static,
{
    let shared = Arc::new((
        setup,
        handler,
        config.clone(),
        spawner.clone(),
        Arc::new(Server(Default::default(), config.protocol_budget)),
    ));
    let connect =
        move |socket: TcpStream, peer, closing: CancellationToken, handlers: ConnectionHandlers| {
            let shared = shared.clone();
            async move {
                let (setup, handler, config, spawn, server) = &*shared;
                let Some((io, protocol)) =
                    prepare(socket, setup, config.setup_timeout, &closing).await?
                else {
                    return Ok(());
                };
                let full = (
                    Stage::Setup,
                    Error::InvalidState("server protocol budget exhausted"),
                );
                match protocol {
                    Protocol::Http11 => {
                        let left = config
                            .max_requests_per_connection
                            .map(|n| AtomicU64::new(n.get()));
                        let left = &left;
                        let transport = Transport {
                            io,
                            _budget: Budget::http1(server.clone(), config.connection.limits)
                                .ok_or(full)?,
                        };
                        ServerConnection::new(transport, config.connection.clone())
                            .peer(peer)
                            .shutdown(closing.clone())
                            .monitor(config.monitor.clone())
                            .supervise(handlers)
                            .run_staged(&|mut x| {
                                let stop = closing.clone();
                                async move {
                                    if x.request().version != Version::Http11
                                        || (x.request().headers.contains("upgrade")
                                            && !x.request().offers_upgrade("websocket"))
                                    {
                                        x.close();
                                        return x.respond(Response::new(Status::BAD_REQUEST)).await;
                                    }
                                    if left.as_ref().is_some_and(|n| n.fetch_sub(1, Relaxed) == 1) {
                                        x.close();
                                    }
                                    handler(RequestExchange::new(
                                        Side::One(x),
                                        peer,
                                        stop,
                                        &config.connection,
                                    ))
                                    .await
                                }
                            })
                            .await
                    }
                    Protocol::H2 => {
                        let mut driver =
                            Driver::new(io, spawn.clone(), server.clone(), 1).ok_or(full)?;
                        driver.requests_left = config.max_requests_per_connection.map(|n| n.get());
                        let monitor = config.monitor.clone();
                        driver.headers = Some(HeaderPolicy {
                            limits: config.connection.limits,
                            rejected: Box::new(move |stream, error| {
                                use ritsu_http_proto::h2::streams::Error::EnhanceYourCalm;
                                monitor.report(crate::Event::HeaderRejected {
                                    peer,
                                    stream,
                                    error: error
                                        .map_or(Error::Http2(EnhanceYourCalm), Error::Parse),
                                });
                            }),
                        });
                        let stop = closing.clone();
                        let service = shared.clone();
                        let dispatch = move |mut x: Endpoint| {
                            let service = service.clone();
                            let stop = stop.clone();
                            let handlers = handlers.clone();
                            async move {
                                let _request = service.2.monitor.request();
                                if x.request
                                    .headers()
                                    .get_all("expect")
                                    .any(|v| !v.eq_ignore_ascii_case(b"100-continue"))
                                {
                                    return x
                                        .respond(
                                            Response::new(Status::EXPECTATION_FAILED),
                                            Headers::new(),
                                        )
                                        .await;
                                }
                                let active = handlers
                                    .admit(HandlerStream::Http2(x.stream_id))
                                    .ok_or(())?;
                                // Destroy the user future before dropping its registration.
                                let request = guarded_inline(|| async {
                                    (service.1)(RequestExchange::new(
                                        Side::Two(x),
                                        peer,
                                        stop,
                                        &service.2.connection,
                                    ))
                                    .await
                                });
                                match either(active.cancelled(), request).await {
                                    Either::Left(()) => Err(()),
                                    Either::Right(Some(result)) => result.map_err(|_| ()),
                                    Either::Right(None) => {
                                        active.panicked();
                                        Err(())
                                    }
                                }
                            }
                        };
                        let (result, live) = driver
                            .run(
                                Monotonic::new(),
                                closing,
                                config.clone(),
                                Arc::new(dispatch),
                            )
                            .await;
                        if live != 0 {
                            return Err((Stage::Handler, Error::Timeout("stream cleanup")));
                        }
                        result.map_err(|code| (Stage::Protocol, Error::Http2(code)))
                    }
                }
            }
        };
    accept_loop(listener, spawner, config, shutdown, connect).await
}
