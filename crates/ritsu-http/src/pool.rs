//! A client that keeps idle connections for each origin.
#[path = "pool_open.rs"]
mod pool_open;
use pool_open::{Opened, OriginSlots};
#[path = "idle_steps.rs"]
mod idle_steps;
#[path = "pool_steps.rs"]
mod steps;
use crate::{
    body::Body,
    client::{ClientConnection, ConnectionConfig},
    proto::{Headers, InvalidHeader, Method, ResponseHead},
    url::{
        follow::{Issued, Ready, Sent, Ticket},
        resolve_target, Origin, Scheme, Url,
    },
    Error,
};
use ritsu::{
    fs::FileSystem,
    io::{AsyncRead, AsyncWrite, TcpStream},
    sync::{OwnedPermit, Semaphore},
    time::timeout,
};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use steps::{prepare, redirect, retry_body, Redirect};

/// Limits for a [Client]. Start with the defaults so new limits can be added.
///
/// ```
/// use ritsu_http::ClientConfig;
///
/// let mut config = ClientConfig::default();
/// config.max_connections = 32;
/// config.connection.response_timeout = std::time::Duration::from_secs(5);
/// ```
///
/// Outside this crate, even a literal with update syntax is not allowed:
///
/// ```compile_fail,E0639
/// use ritsu_http::ClientConfig;
/// let config = ClientConfig { max_connections: 32, ..ClientConfig::default() };
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ClientConfig {
    /// Limits for each connection.
    pub connection: ConnectionConfig,
    /// Longest time for the connector to produce a stream.
    pub connect_timeout: Duration,
    /// Most connections open to one origin, including idle ones. Values
    /// below one count as one.
    pub max_connections_per_origin: usize,
    /// Most connections open in total. Both limits count one place per connector
    /// call through stream destruction, not individual addresses raced within a call.
    /// An idle connection to another origin
    /// closes to make room. Values below one count as one.
    pub max_connections: usize,
    /// Longest wait for a place under these limits.
    pub acquire_timeout: Duration,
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
            max_connections_per_origin: 64,
            max_connections: 256,
            acquire_timeout: Duration::from_secs(30),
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
    type Stream = TcpStream;

    async fn connect(&self, origin: &Origin) -> io::Result<TcpStream> {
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
        let stream = TcpStream::connect_any(&addresses, ATTEMPT).await?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
}

/// Fields drop in order, so the count includes a closing connection.
struct Pooled<S> {
    connection: ClientConnection<S>,
    opened: Opened,
}

/// The right to use one connection. Taken before looking for an idle one
/// and released after returning it, so a waiter always finds it.
struct Lease {
    _origin: OwnedPermit,
    /// Keeps the entry of this origin alive.
    slots: Arc<OriginSlots>,
    _total: OwnedPermit,
}

struct Idle<S> {
    since: Instant,
    pooled: Pooled<S>,
}

type IdleMap<S> = HashMap<Origin, VecDeque<Idle<S>>>;

/// Remove the connection that has been idle for the longest time.
fn pop_oldest<S>(idle: &mut IdleMap<S>) -> Option<Idle<S>> {
    let queue = idle
        .values_mut()
        .filter(|queue| !queue.is_empty())
        .min_by_key(|queue| queue[0].since)?;
    pool_open::evict(queue)
}

struct Pool<S> {
    idle: Mutex<IdleMap<S>>,
    open: Arc<AtomicUsize>,
    max_open: usize,
    slots: Semaphore,
    origins: Mutex<HashMap<Origin, Arc<OriginSlots>>>,
    max_per_origin: usize,
    per_origin: usize,
    total: usize,
    timeout: Duration,
}

impl<S: AsyncRead + AsyncWrite> Pool<S> {
    /// Apply a change after removing expired connections. Everything removed
    /// is destroyed after unlocking.
    fn update<T>(&self, change: impl FnOnce(&mut IdleMap<S>, &mut Vec<Idle<S>>) -> T) -> T {
        let mut removed = Vec::new();
        let mut idle = self.idle.lock().unwrap();
        let now = Instant::now();
        // Each queue is ordered by age.
        for queue in idle.values_mut() {
            idle_steps::expire(queue, &mut removed, |c| {
                idle_steps::elapsed(
                    now.duration_since(c.since).as_nanos(),
                    self.timeout.as_nanos(),
                )
            });
        }
        let result = change(&mut idle, &mut removed);
        idle.retain(|_, queue| !queue.is_empty());
        drop(idle);
        drop(removed);
        result
    }

    /// Wait in line for this origin, then in line for the total. No holder
    /// of a total permit waits for an origin, so this cannot deadlock.
    /// Dropping the future gives up both places.
    async fn acquire(&self, origin: &Origin) -> Lease {
        let slots = {
            let mut origins = self.origins.lock().unwrap();
            // Without a second owner nobody holds or awaits a permit.
            origins.retain(|_, slots| pool_open::keep_account(Arc::strong_count(slots)));
            origins
                .entry(origin.clone())
                .or_insert_with(|| {
                    Arc::new(OriginSlots {
                        permits: Semaphore::new(self.max_per_origin),
                        open: AtomicUsize::new(0),
                        total: self.open.clone(),
                    })
                })
                .clone()
        };
        Lease {
            _origin: slots.permits.acquire().await,
            slots,
            _total: self.slots.acquire().await,
        }
    }

    /// Prefer the most recently used connection, which is the least likely
    /// to have been closed by the server.
    fn take(&self, origin: &Origin) -> Option<Pooled<S>> {
        self.update(|idle, _| idle_steps::checkout(idle.get_mut(origin)?))
            .map(|idle| idle.pooled)
    }

    fn put(&self, origin: Origin, pooled: Pooled<S>) {
        if self.per_origin == 0 || self.total == 0 {
            return;
        }
        self.update(|idle, removed| {
            let queue = idle.entry(origin).or_default();
            idle_steps::insert(queue, removed, self.per_origin, || Idle {
                since: Instant::now(),
                pooled,
            });
            if idle.values().map(VecDeque::len).sum::<usize>() > self.total {
                removed.extend(pop_oldest(idle));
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
/// Requests beyond the connection limits wait in order of arrival, first
/// for their origin and then for the total. A response keeps its connection
/// until dropped. Waiting for another request while holding responses can
/// therefore last until the timeout.
///
/// A request that waits and is only kept, neither polled nor dropped, can get a place and
/// keep it from the others in the same way. Drop a pending request, instead of keeping it
/// across other work.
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
            open: Arc::default(),
            max_open: config.max_connections.max(1),
            slots: Semaphore::new(config.max_connections.max(1)),
            origins: Mutex::default(),
            max_per_origin: config.max_connections_per_origin.max(1),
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

    /// Send a GET request without additional fields. As with [Self::request],
    /// dropping the future closes its connection but cannot undo a request.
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
        headers: Headers,
        mut body: Body,
    ) -> Result<ClientResponse<C::Stream>, Error> {
        if headers.contains("host") {
            return Err(InvalidHeader::Name.into());
        }
        let mut ready = Ready::start(Url::parse(url).map_err(Error::other)?, headers);
        let mut redirects = self.0.config.max_redirects;
        loop {
            let replay = body.replay();
            let (sent, ticket) = ready.dispatch();
            let (response, issued) = self.exchange(&method, &sent, ticket, body).await?;
            if redirects == 0 {
                return Ok(response);
            }
            redirects -= 1;
            let code = response.head.status.code();
            let Some(raw) = response.head.headers.get("location") else {
                return Ok(response);
            };
            let Some((next, current, end, location)) =
                sent.locate(issued, raw, ritsu_http_proto::valid_host)
            else {
                return Ok(response);
            };
            let Ok(target) = resolve_target(&current, location, end) else {
                return Ok(response);
            };
            let (moved, downgrade) = next.policy();
            let get;
            body = match redirect(
                code,
                method == Method::Head,
                method == Method::Post,
                downgrade,
                moved,
                replay.as_ref().is_some_and(Body::is_empty),
                replay,
            ) {
                Redirect::Stop => return Ok(response),
                Redirect::Get => {
                    method = Method::Get;
                    get = true;
                    Body::empty()
                }
                Redirect::Keep(body) => {
                    get = false;
                    body
                }
            };
            ready = next.advance(target, get);
        }
    }

    async fn exchange(
        &self,
        method: &Method,
        sent: &Sent,
        ticket: Ticket,
        body: Body,
    ) -> Result<(ClientResponse<C::Stream>, Issued), Error> {
        let (url, headers, host, issued) = sent.parts(ticket);
        let Shared {
            connector,
            config,
            pool,
        } = &*self.0;
        let origin = url.origin();
        let mut headers = headers.clone();
        headers.append("Host", host)?;
        let lease = timeout(config.acquire_timeout, pool.acquire(origin))
            .await
            .map_err(|_| Error::Timeout("connection limit"))?;
        let answered = |head, pooled, lease| ClientResponse {
            head,
            url: url.clone(),
            pooled: Some(pooled),
            pool: pool.clone(),
            _lease: lease,
        };
        let mut body = body;
        while let Some(mut pooled) = pool.take(origin) {
            let connection = &mut pooled.connection;
            let Ok(checked) = connection.check_idle().await else {
                continue;
            };
            if !checked.is_idle() {
                continue;
            }
            let mut replay = prepare(body.replay(), method.is_idempotent());
            let result = checked.attempt(method, url.target(), &headers, body);
            match result.await {
                Ok(head) => return Ok((answered(head, pooled, lease), issued)),
                Err(failed) => match retry_body(&mut replay, failed.unanswered) {
                    Some(replay) => body = replay,
                    None => return Err(failed.error),
                },
            }
            break;
        }
        // Only a stream that another thread is closing right now delays this.
        let mut waiting = None;
        let opened = loop {
            if let Some(opened) = pool.open(origin, &lease.slots) {
                break opened;
            }
            if waiting.get_or_insert_with(Instant::now).elapsed() >= config.acquire_timeout {
                return Err(Error::Timeout("connection limit"));
            }
            ritsu::coop::yield_now().await;
        };
        let stream = timeout(config.connect_timeout, connector.connect(origin))
            .await
            .map_err(|_| Error::Timeout("connect"))??;
        let mut pooled = Pooled {
            connection: ClientConnection::new(stream, config.connection.clone()),
            opened,
        };
        let head = pooled
            .connection
            .send(method, url.target(), &headers, body)
            .await?;
        Ok((answered(head, pooled, lease), issued))
    }

    /// Number of idle connections that have not expired.
    pub fn idle_connections(&self) -> usize {
        let count = |idle: &mut IdleMap<_>, _: &mut _| idle.values().map(VecDeque::len).sum();
        self.0.pool.update(count)
    }

    /// Number of open connections, including idle ones and attempts to connect.
    pub fn open_connections(&self) -> usize {
        self.0.pool.open.load(Ordering::Relaxed)
    }

    /// Close every idle connection. Active ones may still return later.
    pub fn close_idle(&self) {
        let idle = std::mem::take(&mut *self.0.pool.idle.lock().unwrap());
        drop(idle);
    }
}

/// A response whose body is still on its connection.
///
/// The connection returns to the pool when this value is dropped after
/// reading the body to its end. Otherwise it is closed. Debug output shows
/// only the numeric status, not the URL, reason phrase, headers or body.
pub struct ClientResponse<S: AsyncRead + AsyncWrite> {
    head: ResponseHead,
    url: Url,
    pooled: Option<Pooled<S>>,
    pool: Arc<Pool<S>>,
    // Released after the drop below has returned the connection.
    _lease: Lease,
}

impl<S: AsyncRead + AsyncWrite> std::fmt::Debug for ClientResponse<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientResponse")
            .field("status", &self.head.status.code())
            .finish()
    }
}

impl<S: AsyncRead + AsyncWrite> ClientResponse<S> {
    fn connection(&mut self) -> &mut ClientConnection<S> {
        let pooled = self.pooled.as_mut().expect("present until drop");
        &mut pooled.connection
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
        self.pooled.as_ref()?.connection.trailers()
    }
}

impl<S: AsyncRead + AsyncWrite> Drop for ClientResponse<S> {
    fn drop(&mut self) {
        if let Some(mut pooled) = self.pooled.take() {
            if pooled.connection.is_reusable() {
                pooled.connection.relax();
                self.pool.put(self.url.origin().clone(), pooled);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Wake, Waker};

    #[derive(Default)]
    struct Flag(std::sync::atomic::AtomicBool);
    impl Wake for Flag {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn a_detached_place_delays_connect_until_release() {
        struct Refuse(AtomicUsize);
        impl Connect for Refuse {
            type Stream = TcpStream;
            async fn connect(&self, _: &Origin) -> io::Result<TcpStream> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Err(io::ErrorKind::ConnectionRefused.into())
            }
        }
        ritsu::LocalExecutor::new().run_until(async {
            let client = Client::new(
                Refuse(AtomicUsize::new(0)),
                ClientConfig {
                    max_connections: 1,
                    max_connections_per_origin: 1,
                    ..ClientConfig::default()
                },
            );
            let pool = &client.0.pool;
            let url = Url::parse("http://a/").unwrap();
            let lease = pool.acquire(url.origin()).await;
            let closing = pool.open(url.origin(), &lease.slots).unwrap();
            drop(lease);
            let mut cx = Context::from_waker(Waker::noop());
            let mut cancelled = Box::pin(client.get("http://b/"));
            assert!(cancelled.as_mut().poll(&mut cx).is_pending());
            drop(cancelled);
            let b = Url::parse("http://b/").unwrap();
            let retry = pool.acquire(b.origin()).await;
            assert_eq!(retry.slots.open.load(Ordering::Relaxed), 0);
            assert!(pool.open(b.origin(), &retry.slots).is_none());
            assert_eq!(retry.slots.open.load(Ordering::Relaxed), 0);
            assert_eq!(client.open_connections(), 1);
            drop(retry);
            let mut next = std::pin::pin!(client.get("http://a/"));
            assert!(next.as_mut().poll(&mut cx).is_pending());
            assert_eq!(client.0.connector.0.load(Ordering::Relaxed), 0);
            drop(closing);
            assert!(next.await.is_err());
            assert_eq!(client.0.connector.0.load(Ordering::Relaxed), 1);
            assert_eq!(client.open_connections(), 0);
        });
    }

    #[test]
    fn a_close_is_not_a_permit_release() {
        let client = Client::new(
            TcpConnector::new(),
            ClientConfig {
                max_connections: 1,
                max_connections_per_origin: 1,
                ..ClientConfig::default()
            },
        );
        let pool = &client.0.pool;
        let url = Url::parse("http://a/").unwrap();
        let origin = url.origin();
        let mut noop = Context::from_waker(Waker::noop());
        let std::task::Poll::Ready(lease) = std::pin::pin!(pool.acquire(origin)).poll(&mut noop)
        else {
            panic!("empty pool must admit the first request");
        };
        let opened = pool.open(origin, &lease.slots).unwrap();
        let first = Arc::new(Flag::default());
        let second = Arc::new(Flag::default());
        let mut selected = Box::pin(pool.acquire(origin));
        let mut next = std::pin::pin!(pool.acquire(origin));
        assert!(selected
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(first.clone())))
            .is_pending());
        assert!(next
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(second.clone())))
            .is_pending());
        drop(opened);
        assert_eq!(client.open_connections(), 0);
        assert!(!first.0.load(Ordering::Relaxed));
        drop(lease);
        assert!(first.0.load(Ordering::Relaxed));
        assert!(!second.0.load(Ordering::Relaxed));
        drop(selected);
        assert!(second.0.load(Ordering::Relaxed));
        assert!(next.as_mut().poll(&mut noop).is_ready());
    }

    #[test]
    fn cancellation_passes_on_both_stages_of_admission() {
        let client = Client::new(
            TcpConnector::new(),
            ClientConfig {
                max_connections: 1,
                max_connections_per_origin: 1,
                ..ClientConfig::default()
            },
        );
        let pool = &client.0.pool;
        let a = Url::parse("http://a/").unwrap();
        let b = Url::parse("http://b/").unwrap();
        let mut noop = Context::from_waker(Waker::noop());
        let held = std::pin::pin!(pool.acquire(a.origin())).poll(&mut noop);
        assert!(held.is_ready());
        let mut partial = Box::pin(pool.acquire(b.origin()));
        assert!(partial.as_mut().poll(&mut noop).is_pending());

        let flag = Arc::new(Flag::default());
        let waker = Waker::from(flag.clone());
        let mut cx = Context::from_waker(&waker);
        let mut next = Box::pin(pool.acquire(b.origin()));
        assert!(next.as_mut().poll(&mut cx).is_pending());
        assert!(!flag.0.load(Ordering::Relaxed));
        drop(partial); // Release B's origin permit while A still holds the total.
        assert!(flag.0.swap(false, Ordering::Relaxed));
        assert!(next.as_mut().poll(&mut cx).is_pending());
        drop(held);
        assert!(flag.0.swap(false, Ordering::Relaxed));
        // Queue one successor at each stage before cancelling the grant.
        let mut local = Box::pin(pool.acquire(b.origin()));
        assert!(local.as_mut().poll(&mut cx).is_pending());
        let global = Arc::new(Flag::default());
        let other = Waker::from(global.clone());
        let mut waiter = std::pin::pin!(pool.acquire(a.origin()));
        assert!(waiter
            .as_mut()
            .poll(&mut Context::from_waker(&other))
            .is_pending());
        assert!(!flag.0.load(Ordering::Relaxed));
        assert!(!global.0.load(Ordering::Relaxed));
        drop(next);
        assert!(flag.0.swap(false, Ordering::Relaxed));
        assert!(global.0.load(Ordering::Relaxed));
        let grant = waiter.as_mut().poll(&mut noop);
        assert!(grant.is_ready());
        assert!(local.as_mut().poll(&mut cx).is_pending());
        drop(grant);
        assert!(flag.0.load(Ordering::Relaxed));
        drop(local);
        assert!(std::pin::pin!(pool.acquire(b.origin()))
            .poll(&mut noop)
            .is_ready());
    }
}
