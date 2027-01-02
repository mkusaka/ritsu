//! An accept loop with a connection limit and graceful shutdown.
use crate::Phase;
use crate::{
    handlers::{ConnectionHandlers, HandlerBook, Scope},
    monitor::{Event, Monitor, Stage},
    transport::{guarded_inline, now},
    Error, Exchange, HandlerId, ServerConfig, ServerConnection,
};
use ritsu::{
    future::{either, Either},
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream},
    runtime::Spawner,
    sync::{CancellationToken, OwnedPermit, Semaphore},
    time::{sleep, timeout, timeout_at},
};
use std::{
    collections::HashMap,
    fmt,
    future::Future,
    io,
    net::SocketAddr,
    pin::{pin, Pin},
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

/// Limits for a listening server. Clones share the monitor and the token.
#[derive(Clone)]
#[non_exhaustive]
pub struct ServeConfig {
    /// Limits for each connection.
    pub connection: ServerConfig,
    /// Most connections served at once. A stream kept after its connection
    /// task ends, for example after an upgrade, no longer counts. Further
    /// clients wait in the listen backlog. Allow this many tasks in the
    /// runtime. If it is full, an accepted connection waits for a place.
    ///
    /// Also keep this below the limit on open files, with room for the files
    /// and connections of the handlers. macOS takes a connection out of the
    /// backlog before accept fails for lack of a descriptor, so such clients
    /// are lost instead of waiting.
    pub max_connections: usize,
    /// Maximum admitted requests per connection for `requests::serve_requests`.
    /// The last request can finish; HTTP/2 drains every admitted stream.
    /// `None` (default) imposes no count limit. Does not count WebSocket messages.
    #[cfg(feature = "unstable-h2")]
    pub max_requests_per_connection: Option<std::num::NonZeroU64>,
    /// Shared protocol storage in bytes for `requests::serve_requests` only.
    /// Defaults to 512 MiB. Excludes handlers, tasks, sockets and TLS.
    #[cfg(feature = "unstable-h2")]
    pub protocol_budget: usize,
    /// Longest time for the setup function of [serve_with].
    pub setup_timeout: Duration,
    /// Time for active requests to finish after shutdown begins. Handlers
    /// still running afterwards are dropped, see [cleanup](Self::cleanup). This
    /// does not reach an [Exchange] that a handler moved to a task of its own.
    pub grace: Duration,
    /// Time for the connections dropped at the end of the grace period to be
    /// destroyed. A handler that blocks its thread, or whose destructor does,
    /// cannot be dropped. Both durations together are a deadline that starts
    /// with the shutdown. The server then returns and reports such
    /// connections as [running](ServeReport::running).
    ///
    /// Also the time that HTTP/2 handlers have to return if the client leaves
    /// after every response was sent.
    pub cleanup: Duration,
    /// Cancel this to end the grace period at once, at any time. The time for
    /// the [cleanup](Self::cleanup) then starts at once as well. It also
    /// begins the shutdown if that has not happened. Use it to give several
    /// servers and other work one common deadline, instead of dividing it into
    /// durations in advance.
    pub abort: CancellationToken,
    /// First delay after running out of a resource. It doubles up to
    /// max_backoff while the condition lasts.
    pub min_backoff: Duration,
    /// Cap on subsequent delays. The first delay uses `min_backoff` even if it is larger.
    pub max_backoff: Duration,
    /// Counts connections and requests while serving, and reports failures if
    /// made by [Monitor::with_events].
    pub monitor: Monitor,
}
impl fmt::Debug for ServeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut f = f.debug_struct("ServeConfig");
        f.field("connection", &self.connection)
            .field("max_connections", &self.max_connections);
        #[cfg(feature = "unstable-h2")]
        f.field(
            "max_requests_per_connection",
            &self.max_requests_per_connection,
        )
        .field("protocol_budget", &self.protocol_budget);
        f.field("setup_timeout", &self.setup_timeout)
            .field("grace", &self.grace)
            .field("cleanup", &self.cleanup)
            .field("aborted", &self.abort.is_cancelled())
            .field("min_backoff", &self.min_backoff)
            .field("max_backoff", &self.max_backoff)
            .field("monitor", &self.monitor)
            .finish()
    }
}
impl Default for ServeConfig {
    fn default() -> Self {
        Self {
            connection: ServerConfig::default(),
            max_connections: 1024,
            #[cfg(feature = "unstable-h2")]
            max_requests_per_connection: None,
            #[cfg(feature = "unstable-h2")]
            protocol_budget: 512 << 20,
            setup_timeout: Duration::from_secs(10),
            grace: Duration::from_secs(30),
            cleanup: Duration::from_secs(5),
            abort: CancellationToken::new(),
            min_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_secs(1),
            monitor: Monitor::new(),
        }
    }
}

/// What a server did until it stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServeReport {
    /// Accepted connections.
    pub accepted: u64,
    /// Accept attempts that failed without ending the server.
    pub accept_errors: u64,
    /// Connections that ended with an error, including client mistakes.
    pub failed: u64,
    /// Connections still active when the grace period ended.
    pub aborted: usize,
    /// Clients of the aborted connections that were not destroyed in time.
    /// Their tasks still exist. They block a worker, or wait for one that
    /// another task blocks.
    pub running: Vec<SocketAddr>,
    /// Admitted handlers not yet destroyed at the cleanup deadline. These
    /// can outlive their driver or wire stream after cancellation.
    /// A task that never entered a handler is not listed here.
    pub running_handlers: Vec<HandlerId>,
    /// Contained handler panics observed by the listener before return.
    pub panicked_handlers: u64,
}

/// Accept TCP connections and serve each one as a task on the runtime.
///
/// Runs until the token is cancelled. It then stops accepting, lets active
/// requests finish within the [grace period](ServeConfig::grace), drops the rest
/// and waits until every connection task has been destroyed and its place in the
/// runtime is free, for at most [ServeConfig::cleanup]. Accept errors, such as a full descriptor table, are counted
/// and retried after a delay. Returns an error if the runtime is closed or
/// the listener repeatedly reports itself invalid, after stopping in the same
/// way.
///
/// Dropping this future closes the listener and cancels every connection
/// without waiting.
///
/// # A client that leaves
/// An HTTP/1.1 handler that waits on something other than its exchange is not
/// told that the client has gone, because a client that only closes its write
/// side looks the same and still waits for the reply. It holds its place in
/// [max_connections](ServeConfig::max_connections) until it returns, so give
/// such a wait a deadline of its own.
///
/// # Limits of the bound
/// A task cannot be dropped while it blocks its thread in a poll or a
/// destructor. Remaining drivers appear in [ServeReport::running], and
/// unfinished handlers in [ServeReport::running_handlers]. No new handler
/// can enter after the forced cut, but a blocked poll cannot be preempted.
/// [Runtime::shutdown_timeout](ritsu::Runtime::shutdown_timeout) then names
/// the worker. Dropping the runtime instead waits for it without limit.
///
/// The bound needs this future to be polled. On a worker that a handler blocks
/// it is not, so await it in [Runtime::block_on](ritsu::Runtime::block_on) or
/// another runtime. An [Exchange] in a task of its own, a closure on a blocking
/// pool and anything else a handler left running is not waited for or reported.
///
/// To serve several listeners, give all calls the same token and join them.
/// Cancel the token when any of them returns, so that one failure stops all.
pub async fn serve<H, F>(
    listener: TcpListener,
    spawner: Spawner,
    config: ServeConfig,
    shutdown: CancellationToken,
    handler: H,
) -> io::Result<ServeReport>
where
    H: Fn(Exchange<TcpStream>) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), Error>> + Send + 'static,
{
    let setup = |stream| async move { Ok(stream) };
    serve_with(listener, spawner, config, shutdown, setup, handler).await
}

/// As [serve], converting each accepted stream first. Use this for a TLS
/// handshake. The conversion runs in the task of its connection, so a slow
/// client does not delay others. [TcpStream::peer_addr] tells the function who
/// connects, for example to refuse an address before the handshake.
pub async fn serve_with<W, G, S, H, F>(
    listener: TcpListener,
    spawner: Spawner,
    config: ServeConfig,
    shutdown: CancellationToken,
    setup: W,
    handler: H,
) -> io::Result<ServeReport>
where
    W: Fn(TcpStream) -> G + Send + Sync + 'static,
    G: Future<Output = io::Result<S>> + Send + 'static,
    S: AsyncRead + AsyncWrite + 'static,
    H: Fn(Exchange<S>) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), Error>> + Send + 'static,
{
    let mut limits = config.connection.clone();
    limits.listed = true;
    let limits = Arc::new(limits);
    let shared = Arc::new((setup, handler, config.clone()));
    let connect = move |stream: TcpStream, peer, closing: CancellationToken| {
        let (shared, limits) = (shared.clone(), limits.clone());
        async move {
            let (setup, handler, config) = &*shared;
            let Some(stream) = prepare(stream, setup, config.setup_timeout, &closing).await? else {
                return Ok(());
            };
            ServerConnection::shared(stream, limits)
                .peer(peer)
                .shutdown(closing)
                .monitor(config.monitor.clone())
                .run_staged(handler)
                .await
        }
    };
    accept_loop(listener, spawner, config, shutdown, connect).await
}

pub(crate) async fn prepare<S, G: Future<Output = io::Result<S>>>(
    stream: TcpStream,
    setup: impl FnOnce(TcpStream) -> G,
    limit: Duration,
    closing: &CancellationToken,
) -> Result<Option<S>, (Stage, Error)> {
    let _ = stream.set_nodelay(true);
    // Construct the user future inside the guarded poll, not before it.
    let ready = timeout(limit, guarded_inline(|| async { setup(stream).await }));
    let error = match either(ready, closing.cancelled()).await {
        Either::Left(Ok(Some(Ok(io)))) => return Ok(Some(io)),
        Either::Left(Ok(Some(Err(error)))) => error.into(),
        Either::Left(Ok(None)) => io::Error::other("the setup function panicked").into(),
        Either::Left(Err(_)) => Error::Timeout(Phase::ConnectionSetup),
        Either::Right(()) => return Ok(None),
    };
    Err((Stage::Setup, error))
}

/// A source of connections, replaced in tests to produce rare errors.
pub(crate) trait Accept {
    type Stream: Send + 'static;
    fn accept(&self) -> impl Future<Output = io::Result<(Self::Stream, SocketAddr)>> + Send;
}
impl Accept for TcpListener {
    type Stream = TcpStream;
    async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        TcpListener::accept(self).await
    }
}

/// Held by a connection task until it is destroyed.
/// A connection task that lends its entry in the book to each poll of it.
struct Supervised<'a, F> {
    home: &'a mut Option<ConnectionHandlers>,
    future: Pin<&'a mut F>,
}

impl<F: Future> Future for Supervised<'_, F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = &mut *self;
        let _scope = Scope::enter(this.home);
        this.future.as_mut().poll(cx)
    }
}

struct Seat {
    monitor: Monitor,
    peer: SocketAddr,
    ended: bool,
    _permit: OwnedPermit,
}
impl Drop for Seat {
    fn drop(&mut self) {
        self.monitor.disconnected();
        if !self.ended {
            self.monitor.report(Event::Aborted { peer: self.peer });
        }
    }
}

pub(crate) async fn accept_loop<A: Accept, C, F>(
    listener: A,
    spawner: Spawner,
    config: ServeConfig,
    shutdown: CancellationToken,
    connect: C,
) -> io::Result<ServeReport>
where
    C: Fn(A::Stream, SocketAddr, CancellationToken) -> F + Clone + Send + 'static,
    F: Future<Output = Result<(), (Stage, Error)>> + Send + 'static,
{
    if config.max_connections == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let seats = Semaphore::new(config.max_connections);
    // Also stops connections when the server ends for another reason.
    let closing = CancellationToken::new();
    // Dropping the set cancels its tasks. A result arrives only after the task
    // was destroyed and gave up its place in the runtime. Nothing inside a task
    // could tell that.
    let mut tasks = spawner.join_set();
    let mut peers = HashMap::new();
    let mut report = ServeReport::default();
    let handlers = HandlerBook::default();
    let mut backoff = config.min_backoff;
    let mut broken = 0;

    let stop = Stop {
        shutdown,
        abort: config.abort.clone(),
    };

    let result = loop {
        while let Some(Some((key, _))) = now(|| tasks.join_next()).await {
            peers.remove(&key);
        }
        let Either::Right(permit) = either(stop.requested(), seats.acquire()).await else {
            break Ok(());
        };
        let Either::Right(accepted) = either(stop.requested(), listener.accept()).await else {
            break Ok(());
        };
        let (stream, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(error) => {
                drop(permit);
                let failure = classify(&error);
                if matches!(failure, Failure::Listener) {
                    broken += 1;
                    if broken == MAX_LISTENER_ERRORS {
                        break Err(error);
                    }
                } else {
                    broken = 0;
                }
                report.accept_errors += 1;
                config.monitor.report(Event::AcceptFailed { error });
                let delay = !matches!(failure, Failure::Connection);
                if delay && !pause(&mut backoff, &config, &stop).await {
                    break Ok(());
                }
                continue;
            }
        };
        backoff = config.min_backoff;
        broken = 0;
        let Some(id) = report.accepted.checked_add(1) else {
            break Err(io::Error::other("connection identities exhausted"));
        };
        report.accepted = id;
        let connection_handlers = handlers.connection(id);
        config.monitor.connected();
        let mut seat = Seat {
            monitor: config.monitor.clone(),
            peer,
            ended: false,
            _permit: permit,
        };
        let (connect, closing) = (connect.clone(), closing.clone());
        let connection = async move {
            // Made here, so that the task has room for it only once.
            // Locals drop in reverse order: the future and its handler go before the entry.
            let mut home = Some(connection_handlers);
            let future = pin!(connect(stream, peer, closing));
            let result = Supervised {
                home: &mut home,
                future,
            }
            .await;
            seat.ended = true;
            if let Err((stage, error)) = result {
                home.iter().for_each(ConnectionHandlers::failed);
                seat.monitor.report(Event::Failed { peer, stage, error });
            }
            drop(seat);
        };
        #[cfg(feature = "test-clock")]
        let connection = {
            // The replay clock does not otherwise follow a separately spawned connection.
            let clock = ritsu::internal::test_clock::current();
            async move {
                match clock {
                    Some(clock) => clock.scope(connection).await,
                    None => connection.await,
                }
            }
        };
        let connection = Box::pin(connection);
        // A full runtime delays the connection instead of losing it.
        match either(stop.requested(), tasks.spawn_wait(connection)).await {
            Either::Left(()) => break Ok(()),
            Either::Right(Ok(key)) => {
                peers.insert(key, peer);
            }
            Either::Right(Err(_)) => break Err(io::Error::other("the runtime is closed")),
        }
    };

    // Refuse new clients before waiting for the present ones.
    drop(listener);
    let grace_end = ritsu::time::now().checked_add(config.grace);
    closing.cancel();
    let finished = timeout_at(grace_end, async {
        while let Some((key, _)) = tasks.join_next().await {
            peers.remove(&key);
        }
        handlers.empty().await;
    });
    let finished = either(finished, config.abort.cancelled()).await;
    if !matches!(finished, Either::Left(Ok(()))) {
        // An abort can come before the end of the grace period. Being late
        // must not move the deadline.
        let cut = ritsu::time::now();
        let cut = grace_end.map_or(cut, |end| end.min(cut));
        handlers.seal();
        report.aborted = tasks.len();
        tasks.abort_all();
        let destroyed = async {
            while let Some((key, _)) = tasks.join_next().await {
                peers.remove(&key);
            }
            handlers.empty().await;
        };
        let _ = timeout_at(cut.checked_add(config.cleanup), destroyed).await;
        report.running = peers.into_values().collect();
    }
    report.running_handlers = handlers.remaining();
    report.panicked_handlers = handlers.panicked();
    report.failed = handlers.failed();
    result.map(|()| report)
}

struct Stop {
    shutdown: CancellationToken,
    abort: CancellationToken,
}
impl Stop {
    async fn requested(&self) {
        either(self.shutdown.cancelled(), self.abort.cancelled()).await;
    }
}

/// Wait before another attempt. Returns false if shutdown began instead.
async fn pause(backoff: &mut Duration, config: &ServeConfig, stop: &Stop) -> bool {
    let delay = *backoff;
    *backoff = delay.saturating_mul(2).min(config.max_backoff);
    matches!(
        either(stop.requested(), sleep(delay)).await,
        Either::Right(())
    )
}

/// Consecutive listener errors after which the server gives up.
const MAX_LISTENER_ERRORS: u32 = 8;

enum Failure {
    /// Only the connection being accepted is lost.
    Connection,
    /// The listener itself may be unusable.
    Listener,
    /// Anything else, such as a full descriptor table. Accept reports many
    /// errors that concern the system or the network and pass later.
    Temporary,
}

fn classify(error: &io::Error) -> Failure {
    use io::ErrorKind::*;
    // EBADF and ENOTSOCK, which have no kind. EINVAL is InvalidInput.
    #[cfg(target_os = "linux")]
    const BROKEN: [i32; 2] = [9, 88];
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    const BROKEN: [i32; 2] = [9, 38];
    #[cfg(windows)]
    const BROKEN: [i32; 2] = [10009, 10038];
    match error.kind() {
        ConnectionAborted | ConnectionReset | Interrupted => Failure::Connection,
        InvalidInput => Failure::Listener,
        _ if error
            .raw_os_error()
            .is_some_and(|code| BROKEN.contains(&code)) =>
        {
            Failure::Listener
        }
        _ => Failure::Temporary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ritsu::{LocalExecutor, Runtime};
    use std::sync::atomic::Ordering;
    use std::{
        collections::VecDeque,
        future::pending,
        sync::{
            atomic::{AtomicBool, AtomicUsize},
            Condvar, Mutex,
        },
        task::{Context, Poll, Wake, Waker},
        time::Instant,
    };

    /// Yields the scripted results, then waits forever.
    struct Fake(Mutex<VecDeque<io::Result<u32>>>);
    impl Fake {
        fn new(results: impl IntoIterator<Item = io::Result<u32>>) -> Self {
            Self(Mutex::new(results.into_iter().collect()))
        }
    }
    impl Accept for Fake {
        type Stream = u32;
        async fn accept(&self) -> io::Result<(u32, SocketAddr)> {
            let next = self.0.lock().unwrap().pop_front();
            match next {
                Some(result) => result.map(|n| (n, ([127, 0, 0, 1], 1).into())),
                None => pending().await,
            }
        }
    }

    fn config() -> ServeConfig {
        let mut config = ServeConfig::default();
        (config.min_backoff, config.max_backoff) =
            (Duration::from_millis(1), Duration::from_millis(4));
        config
    }

    fn within<T>(future: impl Future<Output = T>) -> T {
        LocalExecutor::new()
            .run_until(timeout(Duration::from_secs(30), future))
            .expect("test timed out")
    }

    #[test]
    fn temporary_accept_errors_do_not_stop_the_server() {
        let runtime = Runtime::new(1, 8).unwrap();
        let os = io::Error::from_raw_os_error;
        let listener = Fake::new([
            Ok(1),
            Err(os(24)),
            Err(os(24)),
            Err(os(23)),
            Err(io::ErrorKind::ConnectionAborted.into()),
            Ok(2),
        ]);
        let stop = CancellationToken::new();
        let sum = Arc::new(AtomicUsize::new(0));
        let (seen, token) = (sum.clone(), stop.clone());
        let connect = move |n: u32, _, _| {
            let (seen, token) = (seen.clone(), token.clone());
            async move {
                if seen.fetch_add(n as usize, Ordering::Relaxed) + n as usize == 3 {
                    token.cancel();
                }
                Err((Stage::Head, Error::UnexpectedEof))
            }
        };
        let report = within(accept_loop(
            listener,
            runtime.spawner(),
            config(),
            stop,
            connect,
        ));
        let mut expected = ServeReport::default();
        (expected.accepted, expected.accept_errors, expected.failed) = (2, 4, 2);
        assert_eq!(report.unwrap(), expected);
    }

    #[test]
    fn unknown_accept_errors_are_retried() {
        let runtime = Runtime::new(1, 8).unwrap();
        // Linux reports pending network errors of the new socket here. A
        // listener error is also believed only when it repeats.
        #[cfg(target_os = "linux")]
        let codes = [92, 112, 64, 95, 71, 105, 22];
        #[cfg(not(target_os = "linux"))]
        let codes = [42, 64, 102, 100, 55, 22, 9];
        let errors = codes.map(|code| Err(io::Error::from_raw_os_error(code)));
        let listener = Fake::new(errors.into_iter().chain([Ok(1)]));
        let stop = CancellationToken::new();
        let token = stop.clone();
        let connect = move |_, _, _| {
            token.cancel();
            async { Ok(()) }
        };
        let serving = accept_loop(listener, runtime.spawner(), config(), stop, connect);
        let report = within(serving).unwrap();
        assert_eq!((report.accepted, report.accept_errors), (1, 7));
    }

    #[test]
    fn a_broken_listener_stops_active_connections_and_reports() {
        let runtime = Runtime::new(1, 8).unwrap();
        let broken = || Err(io::ErrorKind::InvalidInput.into());
        let listener = Fake::new([Ok(1)].into_iter().chain((0..100).map(|_| broken())));
        let ended = Arc::new(AtomicUsize::new(0));
        let count = ended.clone();
        let connect = move |_, _, closing: CancellationToken| {
            let count = count.clone();
            async move {
                closing.cancelled().await;
                count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        };
        let stop = CancellationToken::new();
        let (monitor, mut events) = Monitor::with_events(8);
        let mut options = config();
        options.monitor = monitor.clone();
        let result = within(accept_loop(
            listener,
            runtime.spawner(),
            options,
            stop,
            connect,
        ));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        // The eighth error goes to the caller instead of the retry queue.
        assert_eq!(monitor.stats().accept_errors, 7);
        for _ in 0..7 {
            assert!(
                matches!(events.try_recv(), Some(Event::AcceptFailed { error })
                if error.kind() == io::ErrorKind::InvalidInput)
            );
        }
        assert_eq!(ended.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_connection_limit_holds_and_a_full_runtime_loses_nothing() {
        // The limit is above the capacity of the runtime in the second run.
        for (capacity, limit) in [(16, 2), (2, 16)] {
            let runtime = Runtime::new(1, capacity).unwrap();
            let listener = Fake::new((0..20).map(Ok));
            let stop = CancellationToken::new();
            let live = Arc::new(AtomicUsize::new(0));
            let done = Arc::new(AtomicUsize::new(0));
            let token = stop.clone();
            let total = done.clone();
            let connect = move |_, _, _| {
                let (live, done, token) = (live.clone(), done.clone(), token.clone());
                async move {
                    assert!(live.fetch_add(1, Ordering::SeqCst) < 2);
                    for _ in 0..10 {
                        ritsu::coop::yield_now().await;
                    }
                    live.fetch_sub(1, Ordering::SeqCst);
                    if done.fetch_add(1, Ordering::SeqCst) == 19 {
                        token.cancel();
                    }
                    Ok(())
                }
            };
            let mut config = config();
            config.max_connections = limit;
            let report = within(accept_loop(
                listener,
                runtime.spawner(),
                config,
                stop,
                connect,
            ));
            assert_eq!(report.unwrap().accepted, 20);
            assert_eq!(total.load(Ordering::SeqCst), 20);
        }
    }

    #[test]
    fn stuck_connections_are_dropped_after_the_grace_period() {
        struct Count(Arc<AtomicUsize>);
        impl Drop for Count {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let runtime = Runtime::new(1, 8).unwrap();
        let drops = Arc::new(AtomicUsize::new(0));
        let stop = CancellationToken::new();
        let (counter, token) = (drops.clone(), stop.clone());
        let connect = move |_, _, _| {
            let (count, token) = (Count(counter.clone()), token.clone());
            async move {
                let _count = count;
                token.cancel();
                pending().await
            }
        };
        let mut config = config();
        config.grace = Duration::from_millis(5);
        let serving = accept_loop(Fake::new([Ok(1)]), runtime.spawner(), config, stop, connect);
        let report = within(serving).unwrap();
        // The task was destroyed before the server returned.
        assert_eq!((report.aborted, drops.load(Ordering::SeqCst)), (1, 1));
    }

    /// Holds the thread that wakes it, once armed.
    #[derive(Default)]
    struct Hold {
        armed: AtomicBool,
        entered: AtomicBool,
        open: Mutex<bool>,
        changed: Condvar,
    }
    impl Wake for Hold {
        fn wake(self: Arc<Self>) {
            if self.armed.swap(false, Ordering::SeqCst) {
                self.entered.store(true, Ordering::SeqCst);
                let open = self.open.lock().unwrap();
                drop(self.changed.wait_while(open, |open| !*open).unwrap());
            }
        }
    }

    /// Whatever tells the server that the last task is done, stop that thread
    /// there. If this happens inside the task, its place is still taken.
    #[test]
    fn the_server_returns_after_the_last_task_gave_up_its_place() {
        for cut_off in [false, true] {
            let runtime = Runtime::new(1, 8).unwrap();
            let (stop, end) = (CancellationToken::new(), CancellationToken::new());
            let started = Arc::new(AtomicBool::new(false));
            let (token, running) = (end.clone(), started.clone());
            let connect = move |_, _, _| {
                let (token, running) = (token.clone(), running.clone());
                async move {
                    running.store(true, Ordering::SeqCst);
                    token.cancelled().await;
                    Ok(())
                }
            };
            let mut config = config();
            config.grace = Duration::from_secs(if cut_off { 0 } else { 1000 });
            config.cleanup = Duration::from_secs(1000);
            let listener = Fake::new([Ok(1)]);
            let serving = accept_loop(listener, runtime.spawner(), config, stop.clone(), connect);
            let mut serving = std::pin::pin!(serving);
            let hold = Arc::new(Hold::default());
            let waker = Waker::from(hold.clone());
            let mut cx = Context::from_waker(&waker);
            let until = |done: &dyn Fn() -> bool| {
                let end = Instant::now() + Duration::from_secs(30);
                while !done() {
                    assert!(Instant::now() < end, "test timed out");
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
            assert!(serving.as_mut().poll(&mut cx).is_pending());
            until(&|| started.load(Ordering::SeqCst));
            stop.cancel();
            hold.armed.store(true, Ordering::SeqCst);
            // With no grace period this poll aborts the task, which can be gone
            // before the poll looks for it.
            let mut early = serving.as_mut().poll(&mut cx);
            if early.is_pending() {
                end.cancel();
                until(&|| hold.entered.load(Ordering::SeqCst));
                early = serving.as_mut().poll(&mut cx);
            }
            let taken = runtime.outstanding_tasks();
            *hold.open.lock().unwrap() = true;
            hold.changed.notify_all();
            let report = match early {
                Poll::Ready(report) => {
                    assert_eq!(taken, 0, "returned beside a task");
                    report
                }
                Poll::Pending => within(serving),
            }
            .unwrap();
            assert_eq!(runtime.outstanding_tasks(), 0);
            assert_eq!(report.aborted, usize::from(cut_off));
            assert!(report.running.is_empty());
        }
    }

    #[test]
    fn a_closed_runtime_ends_the_server() {
        let runtime = Runtime::new(1, 8).unwrap();
        let spawner = runtime.spawner();
        runtime.shutdown();
        let stop = CancellationToken::new();
        let connect = |_, _, _| async { Ok(()) };
        let serving = accept_loop(Fake::new([Ok(1)]), spawner, config(), stop, connect);
        assert!(within(serving).is_err());
    }
}
