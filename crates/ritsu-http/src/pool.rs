//! A client that keeps idle connections for each origin.
use crate::{
    body::Body,
    client::{ClientConnection, ConnectionConfig},
    proto::{Headers, InvalidHeader, Method, ResponseHead},
    url::{Origin, Scheme, Url},
    Error,
};
use ritsu::{
    fs::FileSystem,
    io::{timeout, AsyncRead, AsyncWrite, Stream},
};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Limits for a [Client].
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Limits for each connection.
    pub connection: ConnectionConfig,
    /// Longest time for the connector to produce a stream.
    pub connect_timeout: Duration,
    /// Idle connections kept for one origin. Zero disables reuse.
    pub max_idle_per_origin: usize,
    /// Idle connections kept in total. The oldest one makes room.
    pub max_idle: usize,
    /// Idle time after which a connection is not used again. It is closed
    /// when the pool is next used, or by [Client::close_idle].
    pub idle_timeout: Duration,
    /// Redirects to follow for one request. Zero, the default, returns
    /// every redirect to the caller.
    pub max_redirects: usize,
}
impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            connection: ConnectionConfig::default(),
            connect_timeout: Duration::from_secs(10),
            max_idle_per_origin: 8,
            max_idle: 64,
            idle_timeout: Duration::from_secs(30),
            max_redirects: 0,
        }
    }
}

/// Opens streams for a [Client]. Implement it to add TLS.
pub trait Connect: Send + Sync {
    /// The connected stream.
    type Stream: AsyncRead + AsyncWrite;

    /// Connect to this origin. For https, the implementation must verify
    /// that the peer is the named host. Dropping the future must abandon
    /// the attempt.
    fn connect(&self, origin: &Origin) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

/// Plain TCP for http origins. Refuses https.
///
/// Addresses and localhost work without a resolver. Other names need one,
/// since the system resolver blocks its thread.
#[derive(Clone, Default)]
pub struct TcpConnector {
    resolver: Option<Arc<FileSystem>>,
}
impl TcpConnector {
    /// Connect to literal addresses and localhost only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolve names on this blocking pool.
    pub fn with_resolver(resolver: Arc<FileSystem>) -> Self {
        Self {
            resolver: Some(resolver),
        }
    }
}
impl Connect for TcpConnector {
    type Stream = Stream;

    async fn connect(&self, origin: &Origin) -> io::Result<Stream> {
        // One unreachable address must not use up the whole timeout.
        const ATTEMPT: Duration = Duration::from_secs(5);
        if origin.scheme() != Scheme::Http {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "https needs a TLS connector",
            ));
        }
        let (host, port) = (origin.host(), origin.port());
        let literal = host.trim_start_matches('[').trim_end_matches(']');
        let addresses: Vec<SocketAddr> = if let Ok(address) = literal.parse::<IpAddr>() {
            vec![(address, port).into()]
        } else if host == "localhost" {
            vec![
                (Ipv4Addr::LOCALHOST, port).into(),
                (Ipv6Addr::LOCALHOST, port).into(),
            ]
        } else if let Some(resolver) = &self.resolver {
            resolver.resolve(host, port).await?
        } else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "host names need a resolver",
            ));
        };
        if addresses.is_empty() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        let stream = Stream::connect_any(&addresses, ATTEMPT).await?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
}

struct Idle<S> {
    since: Instant,
    connection: ClientConnection<S>,
}

struct Pool<S> {
    idle: Mutex<HashMap<Origin, VecDeque<Idle<S>>>>,
    per_origin: usize,
    total: usize,
    timeout: Duration,
}

impl<S: AsyncRead + AsyncWrite> Pool<S> {
    /// Apply a change after removing expired connections. Everything removed
    /// is destroyed after unlocking.
    fn update<T>(
        &self,
        change: impl FnOnce(&mut HashMap<Origin, VecDeque<Idle<S>>>, &mut Vec<Idle<S>>) -> T,
    ) -> T {
        let mut removed = Vec::new();
        let mut idle = self.idle.lock().unwrap();
        let now = Instant::now();
        // Each queue is ordered by age.
        for queue in idle.values_mut() {
            while queue
                .front()
                .is_some_and(|c| now.duration_since(c.since) >= self.timeout)
            {
                removed.extend(queue.pop_front());
            }
        }
        let result = change(&mut idle, &mut removed);
        idle.retain(|_, queue| !queue.is_empty());
        drop(idle);
        drop(removed);
        result
    }

    /// Prefer the most recently used connection, which is the least likely
    /// to have been closed by the server.
    fn take(&self, origin: &Origin) -> Option<ClientConnection<S>> {
        self.update(|idle, _| idle.get_mut(origin)?.pop_back())
            .map(|idle| idle.connection)
    }

    fn put(&self, origin: Origin, connection: ClientConnection<S>) {
        if self.per_origin == 0 || self.total == 0 {
            return;
        }
        self.update(|idle, removed| {
            let queue = idle.entry(origin).or_default();
            if queue.len() >= self.per_origin {
                removed.extend(queue.pop_front());
            }
            queue.push_back(Idle {
                since: Instant::now(),
                connection,
            });
            if idle.values().map(VecDeque::len).sum::<usize>() > self.total {
                let oldest = idle
                    .values_mut()
                    .filter(|queue| !queue.is_empty())
                    .min_by_key(|queue| queue[0].since);
                removed.extend(oldest.and_then(VecDeque::pop_front));
            }
        });
    }
}

struct Shared<C: Connect> {
    connector: C,
    config: ClientConfig,
    pool: Arc<Pool<C::Stream>>,
}

/// A client with a pool of idle connections. Clones share the pool.
///
/// Only idle connections are limited. The caller bounds concurrent requests.
///
/// A request is repeated at most once, on a new connection, and only if its
/// method is idempotent and a reused connection closed before any byte of a
/// response. Every other failure is returned.
pub struct Client<C: Connect>(Arc<Shared<C>>);
impl<C: Connect> Clone for Client<C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<C: Connect> Client<C> {
    /// Create a client with an empty pool.
    pub fn new(connector: C, config: ClientConfig) -> Self {
        let pool = Arc::new(Pool {
            idle: Mutex::default(),
            per_origin: config.max_idle_per_origin,
            total: config.max_idle,
            timeout: config.idle_timeout,
        });
        Self(Arc::new(Shared {
            connector,
            config,
            pool,
        }))
    }

    /// Send a GET request without additional fields.
    pub async fn get(&self, url: &str) -> Result<ClientResponse<C::Stream>, Error> {
        self.request(Method::Get, url, Headers::new(), Body::empty())
            .await
    }

    /// Send a request and wait for the response head.
    ///
    /// Host comes from the URL and must not be among the fields. Timeouts
    /// apply to each phase. Wrap the call to bound all of them together.
    /// Dropping the future closes its connection, though the server may
    /// already have acted on the request.
    ///
    /// When following redirects, POST becomes GET after 301 and 302, and
    /// any method except HEAD becomes GET after 303. Only fields describing
    /// content or preferences are sent to a different origin, so no
    /// credential leaves the original one. A redirect is returned instead
    /// of followed if it leads from https to http, would send a body to
    /// another origin or a streamed body twice, has no usable Location or exceeds the limit.
    pub async fn request(
        &self,
        method: Method,
        url: &str,
        headers: Headers,
        body: impl Into<Body>,
    ) -> Result<ClientResponse<C::Stream>, Error> {
        self.follow(method, url, headers, body.into()).await
    }

    async fn follow(
        &self,
        mut method: Method,
        url: &str,
        mut headers: Headers,
        mut body: Body,
    ) -> Result<ClientResponse<C::Stream>, Error> {
        if headers.contains("host") {
            return Err(InvalidHeader::Name.into());
        }
        let mut url = Url::parse(url).map_err(Error::other)?;
        let mut redirects = self.0.config.max_redirects;
        loop {
            let replay = body.replay();
            let response = self.exchange(&method, &url, &headers, body).await?;
            if redirects == 0 {
                return Ok(response);
            }
            redirects -= 1;
            let code = response.head.status.code();
            let location = response.head.headers.get_str("location");
            let next = location.and_then(|location| url.join(location).ok());
            let (301 | 302 | 303 | 307 | 308, Some(next)) = (code, next) else {
                return Ok(response);
            };
            let rewrite = match code {
                303 => method != Method::Head,
                301 | 302 => method == Method::Post,
                _ => false,
            };
            let moved = next.origin() != url.origin();
            let downgrade =
                url.origin().scheme() == Scheme::Https && next.origin().scheme() == Scheme::Http;
            body = match replay {
                _ if downgrade => return Ok(response),
                _ if rewrite => Body::empty(),
                Some(body) if !moved || body.is_empty() => body,
                _ => return Ok(response),
            };
            if rewrite {
                method = Method::Get;
                headers.retain(|name| !describes_content(name));
            }
            if moved {
                headers.retain(|name| describes_content(name) || is_preference(name));
            }
            url = next;
        }
    }

    async fn exchange(
        &self,
        method: &Method,
        url: &Url,
        headers: &Headers,
        body: Body,
    ) -> Result<ClientResponse<C::Stream>, Error> {
        let Shared {
            connector,
            config,
            pool,
        } = &*self.0;
        let origin = url.origin();
        let mut headers = headers.clone();
        headers.append("Host", origin.authority())?;
        let answered = |head, connection| ClientResponse {
            head,
            url: url.clone(),
            connection: Some(connection),
            pool: pool.clone(),
        };
        let mut body = body;
        while let Some(mut connection) = pool.take(origin) {
            if connection.is_stale().await {
                continue;
            }
            let replay = body.replay().filter(|_| method.is_idempotent());
            let result = connection.attempt(method, url.target(), &headers, body);
            match (result.await, replay) {
                (Ok(head), _) => return Ok(answered(head, connection)),
                (Err(failed), Some(replay)) if failed.unanswered => body = replay,
                (Err(failed), _) => return Err(failed.error),
            }
            break;
        }
        let stream = timeout(config.connect_timeout, connector.connect(origin))
            .await
            .map_err(|_| Error::Timeout("connect"))??;
        let mut connection = ClientConnection::new(stream, config.connection.clone());
        let head = connection
            .send(method, url.target(), &headers, body)
            .await?;
        Ok(answered(head, connection))
    }

    /// Number of idle connections that have not expired.
    pub fn idle_connections(&self) -> usize {
        let count =
            |idle: &mut HashMap<_, VecDeque<_>>, _: &mut _| idle.values().map(VecDeque::len).sum();
        self.0.pool.update(count)
    }

    /// Close every idle connection. Active ones may still return later.
    pub fn close_idle(&self) {
        let idle = std::mem::take(&mut *self.0.pool.idle.lock().unwrap());
        drop(idle);
    }
}

fn describes_content(name: &str) -> bool {
    ["content-type", "content-encoding", "content-language"]
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known))
}

/// Fields without identity. Anything unknown could be a credential.
fn is_preference(name: &str) -> bool {
    [
        "accept",
        "accept-encoding",
        "accept-language",
        "cache-control",
        "range",
        "user-agent",
    ]
    .iter()
    .any(|known| name.eq_ignore_ascii_case(known))
}

/// A response whose body is still on its connection.
///
/// The connection returns to the pool when this value is dropped after
/// reading the body to its end. Otherwise it is closed.
pub struct ClientResponse<S: AsyncRead + AsyncWrite> {
    head: ResponseHead,
    url: Url,
    connection: Option<ClientConnection<S>>,
    pool: Arc<Pool<S>>,
}

impl<S: AsyncRead + AsyncWrite> ClientResponse<S> {
    fn connection(&mut self) -> &mut ClientConnection<S> {
        self.connection.as_mut().expect("present until drop")
    }

    /// The status line and header fields.
    pub fn head(&self) -> &ResponseHead {
        &self.head
    }

    /// The URL that produced this response, after any redirects.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// As [ClientConnection::read].
    pub async fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        self.connection().read(dst).await
    }

    /// As [ClientConnection::read_to_end].
    pub async fn read_to_end(&mut self, limit: usize) -> Result<Vec<u8>, Error> {
        self.connection().read_to_end(limit).await
    }

    /// As [ClientConnection::finish_request]. Without it, a request that is
    /// not completely sent is abandoned when this value is dropped.
    pub async fn finish_request(&mut self) -> Result<(), Error> {
        self.connection().finish_request().await
    }

    /// As [ClientConnection::trailers].
    pub fn trailers(&self) -> Option<&Headers> {
        self.connection.as_ref()?.trailers()
    }
}

impl<S: AsyncRead + AsyncWrite> Drop for ClientResponse<S> {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            if connection.is_reusable() {
                self.pool.put(self.url.origin().clone(), connection);
            }
        }
    }
}
