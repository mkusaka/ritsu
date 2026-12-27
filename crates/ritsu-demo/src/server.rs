//! Puts the parts together and takes them apart again.
use crate::{
    chat::Room,
    config::Config,
    hook::{self, Job},
    janitor,
    limit::Limits,
    log,
    metrics::Metrics,
    route,
    store::{Quota, Store},
};
use ritsu::{
    channel::mpmc,
    future::{self, either, Either},
    io::{timeout_at, AsyncRead, AsyncWrite, Listener, Stream},
    runtime::Spawner,
    signal::{Signal, SignalKind},
    supervisor::{ChildSpec, Failure, Restart, Supervisor},
    sync::{CancellationToken, WaitGroup},
    time::Backoff,
};
use ritsu_http::{
    serve_with, BodyRate, Event, Monitor, ServeConfig, ServeReport, ServerConfig, Stage,
};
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
    pub queue: Option<mpmc::Sender<Job>>,
    pub pending: WaitGroup,
    pub stop: CancellationToken,
    pub polling: usize,
}

/// How the service ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Every accepted request and command finished.
    Clean,
    /// The deadline cut something off.
    Forced,
}

/// Run until a signal arrives or a listener fails.
pub fn run(mut config: Config) -> Result<Outcome, Box<dyn Error>> {
    config.data = hook::absolute(&config.data)?;
    let acceptor = match &config.tls {
        Some((cert, key)) => Some(acceptor(cert, key)?),
        None => None,
    };
    let runtime = config.runtime()?;
    let drain = config.drain;
    let writer = log::install().ok_or("the service already ran in this process")?;
    log::capture_panics();
    // Outlives everything that logs, so it is not one of the children.
    let writing = runtime.spawn(writer.run()).map_err(|e| e.to_string())?;
    let spawner = runtime.spawner();
    let polling = runtime.polling_workers();
    let result = runtime.block_on(serve(config, acceptor, spawner, polling));
    let (mut outcome, deadline) = match &result {
        Ok((outcome, deadline)) => (*outcome, *deadline),
        Err(_) => (Outcome::Forced, Instant::now() + drain),
    };
    log::close();
    let rest = deadline.saturating_duration_since(Instant::now());
    if let Err(stuck) = runtime.shutdown_graceful(rest, Duration::from_millis(500)) {
        eprintln!("{stuck}");
        outcome = Outcome::Forced;
    }
    drop(writing);
    result.map(|_| outcome)
}

fn acceptor(cert: &Path, key: &Path) -> Result<Acceptor, Box<dyn Error>> {
    let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
    let mut config = ritsu_tls::server_config(chain, PrivateKeyDer::from_pem_file(key)?)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Acceptor::new(Arc::new(config)))
}

fn limits(app: &App) -> ServeConfig {
    let config = &app.config;
    ServeConfig {
        monitor: app.metrics.http.clone(),
        max_connections: config.max_connections,
        // The rest of the time belongs to commands and to the runtime.
        grace: config.drain * 7 / 10,
        connection: ServerConfig {
            min_body_rate: Some(BodyRate {
                bytes_per_second: 1024,
                grace: Duration::from_secs(10),
            }),
            ..ServerConfig::default()
        },
        ..ServeConfig::default()
    }
}

async fn serve(
    config: Config,
    acceptor: Option<Acceptor>,
    spawner: Spawner,
    polling: usize,
) -> Result<(Outcome, Instant), Box<dyn Error>> {
    // Listen before anything is announced, so that no signal is missed.
    let mut interrupt = Signal::new(SignalKind::INTERRUPT)?;
    let mut terminate = Signal::new(SignalKind::TERMINATE)?;
    let quota = Quota {
        paste: config.max_paste,
        bytes: config.max_store,
        count: config.max_pastes,
    };
    let store = Arc::new(Store::open(&config.data, quota).await?);
    let bind = |addr: Option<_>| addr.map(Listener::bind).transpose();
    let (http, https) = (bind(config.http)?, bind(config.https)?);

    let mut hosts: Vec<_> = ["localhost", "127.0.0.1", "[::1]"]
        .map(str::to_owned)
        .into();
    hosts.extend(config.hosts.iter().cloned());
    let limiter = || config.rate.map(|rate| Limits::new(rate, config.burst));
    let (queue, jobs) = mpmc::bounded::<Job>(64);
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
        config,
    });

    // Cancelled last, after the requests that need the background work.
    let retire = CancellationToken::new();
    let supervisor = background(&app, &spawner, jobs, retire.clone());

    announce(http.as_ref(), https.as_ref())?;
    let deadline = OnceLock::new();
    let signals = async {
        loop {
            // Ends the process at the second signal.
            let kind = ritsu::select! {
                result = interrupt.recv() => result.map(|()| "SIGINT"),
                result = terminate.recv() => result.map(|()| "SIGTERM"),
            };
            match kind {
                Ok(_) if stop.is_cancelled() => {
                    eprintln!("Second signal, exiting without draining");
                    std::process::exit(130);
                }
                Ok(kind) => {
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
        let plain = listen(&app, &spawner, http, |stream| async { Ok(stream) });
        let secure = listen(&app, &spawner, https, move |stream| {
            let acceptor = acceptor.clone();
            async move {
                // Configuration ties the certificate to this listener.
                let acceptor = acceptor.ok_or(io::ErrorKind::InvalidInput)?;
                acceptor.accept(stream).await
            }
        });
        let (plain, secure) = future::join(plain, secure).await;
        let deadline = *deadline.get_or_init(|| Instant::now() + drain);

        // No request is left that could queue a command.
        if let Some(queue) = &app.queue {
            queue.close();
        }
        let commands = timeout_at(deadline - drain / 10, app.pending.wait()).await;
        retire.cancel();

        let mut outcome = Outcome::Clean;
        for (listener, report) in [("http", &plain), ("https", &secure)] {
            let Ok(report) = report else { continue };
            if report.aborted > 0 {
                outcome = Outcome::Forced;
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
        Either::Right((result, ())) => result,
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
        Event::Aborted { peer } => ("connection cut off", Some(peer), &"deadline"),
        Event::AcceptFailed { error } => ("cannot accept", None, error),
        _ => return,
    };
    let peer = peer.map_or("unknown".to_owned(), ToString::to_string);
    log::event("warn", message, &[("peer", &peer), ("error", error)]);
}

/// Serve one listener. If it fails, the other one stops as well.
async fn listen<S, G>(
    app: &Arc<App>,
    spawner: &Spawner,
    listener: Option<Listener>,
    secure: impl Fn(Stream) -> G + Send + Sync + 'static,
) -> io::Result<ServeReport>
where
    S: Transport + AsyncRead + AsyncWrite,
    G: Future<Output = io::Result<S>> + Send + 'static,
{
    let Some(listener) = listener else {
        return Ok(ServeReport::default());
    };
    let shared = app.clone();
    let handler = move |exchange| route::handle(shared.clone(), exchange);
    let config = limits(app);
    let stop = app.stop.clone();
    let result = serve_with(listener, spawner.clone(), config, stop, secure, handler).await;
    app.stop.cancel();
    result
}

/// Supervise the cleanup and the runners of the command.
async fn background(
    app: &Arc<App>,
    spawner: &Spawner,
    jobs: mpmc::Receiver<Job>,
    stop: CancellationToken,
) {
    let spec = ChildSpec {
        // Exhausting a limit would stop every other child too.
        limit: None,
        backoff: Backoff::exponential(Duration::from_millis(50), Duration::from_secs(10)),
        grace: Some(Duration::from_secs(1)),
        ..ChildSpec::new(Restart::OnFailure)
    };
    let supervisor = Supervisor::new(stop);
    let (shared, workers) = (app.clone(), spawner.clone());
    supervisor.add(spec, move |stop| {
        owned(&workers, janitor::work(shared.clone(), stop))
    });
    for _ in 0..app.config.hook.as_ref().map_or(0, |_| app.config.hook_jobs) {
        let (shared, workers, jobs) = (app.clone(), spawner.clone(), jobs.clone());
        supervisor.add(spec, move |stop| {
            let work = hook::work(shared.clone(), jobs.clone(), stop);
            owned(&workers, async move {
                work.await;
                Ok(())
            })
        });
    }
    drop(jobs);
    supervisor
        .run_with(|id, report| {
            let last = match &report.last {
                Some(Err(Failure::Error(error))) => error.as_str(),
                Some(Err(_)) => "lost",
                _ => "ok",
            };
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

/// Run a child on a worker instead of inside the supervisor. Dropping the
/// future cancels the task.
fn owned(
    spawner: &Spawner,
    work: impl Future<Output = io::Result<()>> + Send + 'static,
) -> impl Future<Output = Result<(), String>> + Send {
    let task = spawner.spawn(work).map_err(|error| error.to_string());
    async move {
        let result = match task?.await {
            Ok(result) => result.map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        // The supervisor reports only the last failure, so tell each one.
        if let Err(error) = &result {
            log::event("error", "background task failed", &[("error", error)]);
        }
        result
    }
}

/// Tell the user, or a program that asked for port zero, where to connect.
fn announce(http: Option<&Listener>, https: Option<&Listener>) -> io::Result<()> {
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
