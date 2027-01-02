//! Puts the parts together and takes them apart again.
use crate::{
    chat::Room,
    config::Config,
    hook::{self, Job},
    janitor,
    limit::Limits,
    log,
    metrics::Metrics,
    route, stages,
    store::{Quota, Store},
};
use ritsu::{
    channel,
    future::{self, either, Either},
    io::{AsyncRead, AsyncWrite, PollRead, PollWrite, TcpListener, TcpStream},
    runtime::Spawner,
    signal::{SignalKind, Termination},
    supervisor::{ChildSpec, Failure, Restart, Supervisor},
    sync::{CancellationToken, WaitGroup},
    time::{timeout_at, Backoff, Timer},
};
#[cfg(feature = "unstable-h2")]
use ritsu_http::requests::{serve_requests, Protocol};
use ritsu_http::{BodyRate, Event, Monitor, ServeConfig, ServeReport, Stage};
use ritsu_tls::{
    rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    Acceptor, Transport,
};
use std::{
    error::Error,
    fmt::Display,
    future::Future,
    io::{self, Write},
    path::Path,
    sync::{Arc, OnceLock},
    time::{Duration, Instant, SystemTime},
};

/// State shared by all requests and background tasks.
pub struct App {
    pub config: Config,
    pub hosts: Vec<String>,
    /// Distinguishes the request ids of different runs.
    pub run: u64,
    pub store: Arc<Store>,
    pub room: Room,
    pub limits: Option<Limits>,
    pub metrics: Metrics,
    pub queue: Option<channel::Sender<Job>>,
    pub pending: WaitGroup,
    pub stop: CancellationToken,
    pub polling: usize,
    /// Counts the tasks of the runtime.
    pub spawner: Spawner,
}

/// How the service ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Every accepted request and command finished.
    Clean,
    /// The deadline cut something off.
    Forced,
}

/// Time after the deadline for workers to stop. One that a task blocks is then
/// reported and left behind.
pub const STRAGGLERS: Duration = Duration::from_millis(500);

/// Run until a signal arrives or a listener fails.
pub fn run(mut config: Config) -> Result<Outcome, Box<dyn Error>> {
    config.data = hook::absolute(&config.data)?;
    let acceptor = match &config.tls {
        Some((cert, key)) => Some(acceptor(cert, key)?),
        None => None,
    };
    let runtime = config.runtime()?;
    let (drain, times) = (config.drain, config.chaos_times);
    let writer = log::install().ok_or("the service already ran in this process")?;
    log::capture_panics();
    // Outlives everything that logs, so it is not one of the children.
    let writing = runtime.spawn(writer.run()).map_err(|e| e.to_string())?;
    let spawner = runtime.spawner();
    let polling = runtime.polling_workers();
    let result = runtime.block_on(serve(config, acceptor, spawner, polling));
    stages::reached("service");
    let (mut outcome, deadline) = match &result {
        Ok((outcome, deadline)) => (*outcome, *deadline),
        Err(_) => (Outcome::Forced, Instant::now() + drain),
    };
    log::close();
    let rest = deadline.saturating_duration_since(Instant::now());
    if let Err(stuck) = runtime.shutdown_graceful(rest, STRAGGLERS) {
        eprintln!("{stuck}");
        outcome = Outcome::Forced;
    }
    stages::reached("runtime");
    if times {
        eprintln!("{}", stages::report());
    }
    drop(writing);
    result.map(|_| outcome)
}

fn acceptor(cert: &Path, key: &Path) -> Result<Acceptor, Box<dyn Error>> {
    let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
    let mut config = ritsu_tls::server_config(chain, PrivateKeyDer::from_pem_file(key)?)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    #[cfg(feature = "unstable-h2")]
    config.alpn_protocols.insert(0, b"h2".to_vec());
    Ok(Acceptor::new(Arc::new(config)))
}

fn limits(app: &App) -> ServeConfig {
    let config = &app.config;
    let mut serve = ServeConfig::default();
    serve.monitor = app.metrics.http.clone();
    serve.max_connections = config.max_connections;
    // The rest of the time belongs to commands and to the runtime.
    serve.grace = config.drain * 7 / 10;
    serve.cleanup = config.drain / 10;
    // Pastes are the only bodies that the service reads.
    serve.connection.max_body_bytes = Some(config.max_paste);
    serve.connection.min_body_rate = Some({
        let mut rate = BodyRate::default();
        rate.bytes_per_second = 1024;
        rate.grace = Duration::from_secs(10);
        rate
    });
    serve
}

async fn serve(
    config: Config,
    acceptor: Option<Acceptor>,
    spawner: Spawner,
    polling: usize,
) -> Result<(Outcome, Instant), Box<dyn Error>> {
    // Listen before anything is announced, so that no signal is missed.
    let mut requests = Termination::new()?;
    let quota = Quota {
        paste: config.max_paste,
        bytes: config.max_store,
        count: config.max_pastes,
    };
    let store = Arc::new(Store::open(&config.data, quota).await?);
    let bind = |addr: Option<_>| addr.map(TcpListener::bind).transpose();
    let (http, https) = (bind(config.http)?, bind(config.https)?);

    let mut hosts: Vec<_> = ["localhost", "127.0.0.1", "[::1]"]
        .map(str::to_owned)
        .into();
    hosts.extend(config.hosts.iter().cloned());
    let limiter = || config.rate.map(|rate| Limits::new(rate, config.burst));
    let (queue, jobs) = channel::bounded::<Job>(64);
    let stop = CancellationToken::new();
    let (monitor, mut events) = Monitor::with_events(256);
    let drain = config.drain;
    let app = Arc::new(App {
        room: Room::new(hosts.clone(), limiter()),
        limits: limiter(),
        hosts,
        run: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        store,
        metrics: Metrics::new(monitor),
        queue: config.hook.is_some().then_some(queue),
        pending: WaitGroup::new(),
        stop: stop.clone(),
        polling,
        spawner: spawner.clone(),
        config,
    });

    announce(http.as_ref(), https.as_ref())?;
    let deadline = OnceLock::new();
    // Cancelled last, after the requests that need the background work.
    let retire = CancellationToken::new();
    let supervisor = background(&app, &spawner, jobs, retire.clone());
    // A child can wait for a worker that a request blocks. The runtime cancels
    // the children left behind.
    let supervisor = either(supervisor, async {
        retire.cancelled().await;
        Timer::at(*deadline.get().expect("set before the retirement")).await;
    });
    let signals = async {
        loop {
            // Ends the process at the second signal.
            match requests.recv().await {
                Ok(_) if stop.is_cancelled() => {
                    eprintln!("Second signal, exiting without draining");
                    std::process::exit(130);
                }
                Ok(kind) => {
                    stages::reached("signal");
                    let kind = match kind {
                        SignalKind::INTERRUPT => "SIGINT",
                        _ => "SIGTERM",
                    };
                    log::event("info", "stopping", &[("signal", &kind)]);
                    let _ = deadline.set(Instant::now() + drain);
                    stop.cancel();
                }
                Err(error) => {
                    // Without signals nobody could stop the service properly.
                    log::event("error", "cannot receive signals", &[("error", &error)]);
                    stop.cancel();
                    std::future::pending::<()>().await;
                }
            }
        }
    };

    let main = async {
        let plain = listen(&app, &spawner, http, |stream| async {
            Ok((stream, selected(None)?))
        });
        let secure = listen(&app, &spawner, https, move |stream| {
            let acceptor = acceptor.clone();
            async move {
                // Configuration ties the certificate to this listener.
                let acceptor = acceptor.ok_or(io::ErrorKind::InvalidInput)?;
                let tls = acceptor.accept(stream).await?;
                selected(tls.alpn_protocol()).map(|protocol| (tls, protocol))
            }
        });
        let (plain, secure) = future::join(plain, secure).await;
        stages::reached("listeners");
        let deadline = *deadline.get_or_init(|| Instant::now() + drain);

        // No request is left that could queue a command.
        if let Some(queue) = &app.queue {
            queue.close();
        }
        let commands = timeout_at(deadline - drain / 10, app.pending.wait()).await;
        stages::reached("commands");
        retire.cancel();

        let mut outcome = Outcome::Clean;
        for (listener, report) in [("http", &plain), ("https", &secure)] {
            let Ok(report) = report else { continue };
            if report.aborted > 0 || !report.running_handlers.is_empty() {
                outcome = Outcome::Forced;
            }
            if !report.running.is_empty() {
                // Their worker is named at the end.
                let peers = format!("{:?}", report.running);
                log::event("warn", "requests hold a thread", &[("peers", &peers)]);
            }
            let report = format!("{report:?}");
            let fields: [(&str, &dyn Display); 2] = [("listener", &listener), ("report", &report)];
            log::event("info", "stopped", &fields);
        }
        if commands.is_err() {
            outcome = Outcome::Forced;
            let left = app.pending.remaining();
            log::event("warn", "commands were cut off", &[("count", &left)]);
        }
        plain?;
        secure?;
        Ok((outcome, deadline))
    };
    let watch = async {
        while let Some(event) = events.recv().await {
            observe(&app, &event);
        }
    };
    let endless = future::join(signals, watch);
    let result = match either(endless, future::join(main, supervisor)).await {
        Either::Left(_) => unreachable!("the signal loop never ends"),
        Either::Right((mut result, background)) => {
            if let (Either::Right(()), Ok((outcome, _))) = (&background, &mut result) {
                *outcome = Outcome::Forced;
                log::event("warn", "background tasks were left behind", &[]);
            }
            result
        }
    };
    // Those of the last connections.
    while let Some(event) = events.try_recv() {
        observe(&app, &event);
    }
    result
}

/// Log what went wrong outside of a request. Requests log themselves.
fn observe(app: &App, event: &Event) {
    let (message, peer, error): (_, _, &dyn Display) = match event {
        Event::Failed { peer, stage, error } => {
            let (counter, message) = match stage {
                Stage::Setup => (&app.metrics.handshakes_failed, "handshake failed"),
                Stage::Head => (&app.metrics.heads_failed, "no valid request"),
                _ => return,
            };
            counter.add(1);
            (message, Some(peer), error)
        }
        #[cfg(feature = "unstable-h2")]
        Event::HeaderRejected {
            peer,
            stream,
            error,
        } => {
            app.metrics.heads_failed.add(1);
            log::event(
                "warn",
                "HTTP/2 header limit",
                &[("peer", peer), ("stream", stream), ("error", error)],
            );
            return;
        }
        Event::Aborted { peer } => ("connection cut off", Some(peer), &"deadline"),
        Event::AcceptFailed { error } => ("cannot accept", None, error),
        _ => return,
    };
    let peer = peer.map_or("unknown".to_owned(), ToString::to_string);
    log::event("warn", message, &[("peer", &peer), ("error", error)]);
}

#[cfg(feature = "unstable-h2")]
type Selected = Protocol;
#[cfg(not(feature = "unstable-h2"))]
type Selected = ();

fn selected(alpn: Option<&[u8]>) -> io::Result<Selected> {
    #[cfg(feature = "unstable-h2")]
    return Protocol::alpn(alpn);
    #[cfg(not(feature = "unstable-h2"))]
    match alpn {
        Some(b"http/1.1") | None => Ok(()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Serve one listener. If it fails, the other one stops as well.
async fn listen<S, G>(
    app: &Arc<App>,
    spawner: &Spawner,
    listener: Option<TcpListener>,
    secure: impl Fn(TcpStream) -> G + Send + Sync + 'static,
) -> io::Result<ServeReport>
where
    S: Transport + AsyncRead + AsyncWrite + PollRead + PollWrite,
    G: Future<Output = io::Result<(S, Selected)>> + Send + 'static,
{
    let Some(listener) = listener else {
        return Ok(ServeReport::default());
    };
    let shared = app.clone();
    let handler = move |exchange| route::handle(shared.clone(), exchange);
    let config = limits(app);
    let stop = app.stop.clone();
    #[cfg(feature = "unstable-h2")]
    let result = serve_requests(listener, spawner.clone(), config, stop, secure, handler).await;
    #[cfg(not(feature = "unstable-h2"))]
    let result = ritsu_http::serve_with(
        listener,
        spawner.clone(),
        config,
        stop,
        move |tcp| {
            let ready = secure(tcp);
            async move { ready.await.map(|(io, _)| io) }
        },
        handler,
    )
    .await;
    app.stop.cancel();
    result
}

/// Supervise the cleanup and the runners of the command.
async fn background(
    app: &Arc<App>,
    spawner: &Spawner,
    jobs: channel::Receiver<Job>,
    stop: CancellationToken,
) {
    let mut spec = ChildSpec::new(Restart::OnFailure);
    spec.backoff = Backoff::exponential(Duration::from_millis(50), Duration::from_secs(10));
    spec.grace = Some(Duration::from_secs(1));
    let supervisor = Supervisor::<io::Error>::new(stop).on_restart(|id, event| {
        let fields: [(&str, &dyn Display); 3] = [
            ("child", &format!("{id:?}")),
            ("restarts", &event.restarts),
            ("last", &describe(event.last)),
        ];
        log::event("error", "background task restarts", &fields);
    });
    let shared = app.clone();
    supervisor.add_spawned(spec, spawner, move |stop| {
        janitor::work(shared.clone(), stop)
    });
    for _ in 0..app.config.hook.as_ref().map_or(0, |_| app.config.hook_jobs) {
        let (shared, jobs) = (app.clone(), jobs.clone());
        supervisor.add_spawned(spec, spawner, move |stop| {
            let work = hook::work(shared.clone(), jobs.clone(), stop);
            async move {
                work.await;
                Ok(())
            }
        });
    }
    drop(jobs);
    supervisor
        .run_with(|id, report| {
            let last = report.last.as_ref().map_or("never ran".into(), describe);
            let end = format!("{:?}", report.reason);
            let fields: [(&str, &dyn Display); 4] = [
                ("child", &format!("{id:?}")),
                ("reason", &end),
                ("restarts", &report.restarts),
                ("last", &last),
            ];
            log::event("info", "background task ended", &fields);
        })
        .await;
}

/// How a run ended. The panic hook has already logged the text of a panic.
fn describe(result: &Result<(), Failure<io::Error>>) -> String {
    match result {
        Ok(()) => "ok".into(),
        Err(Failure::Error(error)) => error.to_string(),
        Err(Failure::Panic(_)) => "panicked".into(),
        Err(Failure::Aborted) => "aborted".into(),
    }
}

/// Tell the user, or a program that asked for port zero, where to connect.
fn announce(http: Option<&TcpListener>, https: Option<&TcpListener>) -> io::Result<()> {
    let mut line = "listening".to_owned();
    for (scheme, listener) in [("http", http), ("https", https)] {
        if let Some(listener) = listener {
            line += &format!(" {scheme}={}", listener.local_addr()?);
        }
    }
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{line}")?;
    stdout.flush()
}
