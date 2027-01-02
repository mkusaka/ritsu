//! Turns requests into responses.
use crate::{
    hook::Job,
    log,
    server::App,
    store::{valid_name, Refused, Upload},
};
use ritsu::{
    blocking,
    diagnostics::instrument,
    io::{AsyncRead, AsyncWrite, PollRead, PollWrite},
};
#[cfg(feature = "unstable-h2")]
use ritsu_http::requests::RequestExchange as Exchange;
#[cfg(not(feature = "unstable-h2"))]
use ritsu_http::Exchange;
use ritsu_http::{
    proto::{Headers, Method, Status},
    Error, Response,
};
use ritsu_tls::Transport;
use std::{fmt::Display, fmt::Write, io, sync::Arc, time::Instant};

const PIECE: usize = 64 * 1024;
const HELP: &str = "\
GET    /healthz
GET    /metrics
GET    /summary.json      paste sizes and optional local advisory quota
GET    /pastes            name, size and version of every paste
POST   /pastes            store the body under a new name
PUT    /pastes/NAME       store or replace
GET    /pastes/NAME
DELETE /pastes/NAME
GET    /chat?name=NAME    WebSocket
";

enum Route<'a> {
    Help,
    Health,
    Metrics,
    Summary,
    Pastes,
    Paste(&'a str),
    BadName,
    Chat,
    /// Only with --chaos-routes.
    Chaos(&'a str),
    Unknown,
}

fn route(path: &str) -> Route<'_> {
    match path {
        "/" => Route::Help,
        "/healthz" => Route::Health,
        "/metrics" => Route::Metrics,
        "/summary.json" => Route::Summary,
        "/pastes" => Route::Pastes,
        "/chat" => Route::Chat,
        _ => match (path.strip_prefix("/pastes/"), path.strip_prefix("/chaos/")) {
            (Some(name), _) if valid_name(name) => Route::Paste(name),
            (Some(_), _) => Route::BadName,
            (None, Some(what)) => Route::Chaos(what),
            (None, None) => Route::Unknown,
        },
    }
}

/// Never let go of a thread, for tests of the shutdown.
async fn chaos(what: &str) -> io::Result<()> {
    fn block() {
        loop {
            std::thread::park();
        }
    }
    struct Blocks;
    impl Drop for Blocks {
        fn drop(&mut self) {
            block();
        }
    }
    match what {
        "poll" => block(),
        "pool" => blocking::spawn(block).await?,
        "drop" => {
            let _blocks = Blocks;
            std::future::pending::<()>().await;
        }
        _ => {}
    }
    Ok(())
}

/// Serve one request under its own id.
pub async fn handle<S>(app: Arc<App>, exchange: Exchange<S>) -> Result<(), Error>
where
    S: Transport + AsyncRead + AsyncWrite + PollRead + PollWrite,
{
    let number = app.metrics.requests.next();
    let id = format!("{:x}-{number}", app.run);
    // The name appears if the handler outlives the shutdown.
    let observed = instrument("request", observe(app, number, exchange), |_, _| ());
    log::REQUEST.scope(id, observed).await
}

/// Log and count the outcome.
async fn observe<S>(app: Arc<App>, number: u64, exchange: Exchange<S>) -> Result<(), Error>
where
    S: Transport + AsyncRead + AsyncWrite + PollRead + PollWrite,
{
    let start = Instant::now();
    let request = exchange.request();
    let method = request.method.clone();
    let path: String = request.path().chars().take(200).collect();
    let peer = exchange.peer().map(|peer| peer.to_string());

    let result = answer(&app, number, exchange).await;
    let class = result
        .as_ref()
        .map_or(0, |status| usize::from(status.code() / 100));
    app.metrics.responses[class].add(1);
    let outcome: &dyn Display = match &result {
        Ok(status) => &status.code(),
        Err(error) => error,
    };
    log::event(
        if result.is_ok() { "info" } else { "warn" },
        "request",
        &[
            ("method", &method.as_str()),
            ("path", &path),
            ("peer", &peer.as_deref().unwrap_or("unknown")),
            ("outcome", outcome),
            ("ms", &start.elapsed().as_millis()),
        ],
    );
    result.map(drop)
}

/// The Host names a page or a proxy may use. Checking them stops DNS
/// rebinding, and together with the origin also requests forged by a page.
fn trusted(app: &App, host: &str, headers: &Headers) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    let known = app.hosts.iter().any(|h| h.eq_ignore_ascii_case(name));
    known
        && headers.get_all("origin").all(|origin| {
            let origin = std::str::from_utf8(origin).unwrap_or("");
            let origin = origin.split_once("://").map_or("", |(_, rest)| rest);
            origin.eq_ignore_ascii_case(host)
        })
}

async fn answer<S>(app: &Arc<App>, number: u64, mut exchange: Exchange<S>) -> Result<Status, Error>
where
    S: Transport + AsyncRead + AsyncWrite + PollRead + PollWrite,
{
    let request = exchange.request();
    let read = matches!(request.method, Method::Get | Method::Head);
    let path = request.path().to_owned();
    let route = route(&path);
    #[cfg(not(feature = "unstable-h2"))]
    let (host, headers) = (
        request.headers.get_only("host").unwrap_or_default(),
        &request.headers,
    );
    #[cfg(feature = "unstable-h2")]
    let (host, headers) = (request.authority, request.headers);
    if !trusted(app, host, headers) {
        let response = Response::text(Status::MISDIRECTED_REQUEST, "Unknown host\n");
        return reply(&mut exchange, response).await;
    }
    if let (Some(limits), Some(peer)) = (&app.limits, exchange.peer()) {
        if let Err(delay) = limits.check(peer.ip()) {
            app.metrics.limited.add(1);
            let seconds = delay.as_secs() + 1;
            let response = Response::text(Status::TOO_MANY_REQUESTS, "Slow down\n")
                .header("Retry-After", seconds.to_string())?;
            return reply(&mut exchange, response).await;
        }
    }
    let response = match (route, &exchange.request().method) {
        (Route::Help, _) if read => Response::text(Status::OK, HELP),
        (Route::Health, _) if read => {
            if app.stop.is_cancelled() {
                Response::text(Status::SERVICE_UNAVAILABLE, "stopping\n")
            } else {
                Response::text(Status::OK, "ok\n")
            }
        }
        (Route::Metrics, _) if read => Response::text(Status::OK, metrics(app).await),
        (Route::Summary, _) if read => summary(app).await?,
        (Route::Pastes, _) if read => {
            let mut list = String::new();
            for (name, entry) in app.store.list().await {
                let _ = writeln!(list, "{name} {} {}", entry.size, entry.version);
            }
            Response::text(Status::OK, list)
        }
        (Route::Pastes, Method::Post) => {
            let name = app.store.fresh_name();
            return upload(app, &mut exchange, name).await;
        }
        (Route::Paste(name), Method::Put) => {
            return upload(app, &mut exchange, name.to_owned()).await
        }
        (Route::Paste(name), _) if read => return download(app, &mut exchange, name).await,
        (Route::Paste(name), Method::Delete) => {
            if app.store.delete(name).await? {
                Response::new(Status::NO_CONTENT)
            } else {
                Response::text(Status::NOT_FOUND, "No such paste\n")
            }
        }
        (Route::Chat, _) => {
            let query = exchange.request().query().unwrap_or("");
            match query.strip_prefix("name=").filter(|name| valid_name(name)) {
                Some(name) => {
                    let name = name.to_owned();
                    return app.room.serve(&app.metrics, number, &name, exchange).await;
                }
                None => Response::text(Status::BAD_REQUEST, "Use /chat?name=NAME\n"),
            }
        }
        (Route::Chaos(what), _) if app.config.chaos_routes => {
            chaos(what).await?;
            Response::text(Status::NOT_FOUND, "Not found\n")
        }
        (Route::BadName, _) => Response::text(Status::BAD_REQUEST, "Invalid name\n"),
        (Route::Unknown | Route::Chaos(_), _) => Response::text(Status::NOT_FOUND, "Not found\n"),
        (route, _) => {
            let allow = match route {
                Route::Pastes => "GET, HEAD, POST",
                Route::Paste(_) => "GET, HEAD, PUT, DELETE",
                _ => "GET, HEAD",
            };
            Response::text(Status::METHOD_NOT_ALLOWED, "Method not allowed\n")
                .header("Allow", allow)?
        }
    };
    reply(&mut exchange, response).await
}

/// Fields of every response.
fn common(headers: &mut Headers) -> Result<(), Error> {
    headers.set("X-Request-Id", log::REQUEST.get())?;
    headers.set("X-Content-Type-Options", "nosniff")?;
    headers.set("Cache-Control", "no-store")?;
    Ok(())
}

async fn reply<S: AsyncRead + AsyncWrite + PollRead + PollWrite>(
    exchange: &mut Exchange<S>,
    mut response: Response,
) -> Result<Status, Error> {
    common(&mut response.headers)?;
    let status = response.status;
    exchange.respond(response).await?;
    Ok(status)
}

async fn local_quota(port: u16) -> Result<u64, Error> {
    use ritsu::time::{timeout, Backoff, Retry};
    use ritsu_http::{Client, ClientConfig, TcpConnector};
    use std::{num::NonZeroU32, time::Duration};

    // Only the operator selects the port. The client does not follow redirects.
    let url = format!("http://127.0.0.1:{port}/kv/quota");
    let client = Client::new(TcpConnector::new(), ClientConfig::default());
    let fetch = || async {
        let mut response = client.get(&url).await?;
        if response.head().status != Status::OK {
            return Err(Error::other(format!(
                "quota returned {}",
                response.head().status.code()
            )));
        }
        response.read_to_end(20).await
    };
    let delay = Backoff::exponential(Duration::from_millis(25), Duration::from_millis(100));
    let bytes = Retry::new(NonZeroU32::new(2).unwrap(), delay)
        .run_if(
            |e| matches!(e, Error::Timeout(_) | Error::Io(_) | Error::UnexpectedEof),
            |_| async { timeout(Duration::from_secs(1), fetch()).await? },
        )
        .await
        .map_err(Error::other)?;
    std::str::from_utf8(&bytes)
        .map_err(Error::other)?
        .parse()
        .map_err(Error::other)
}

async fn summary(app: &App) -> Result<Response, Error> {
    let quota = match std::env::var("RITSU_DEMO_QUOTA_PORT") {
        Err(std::env::VarError::NotPresent) => app.config.max_store,
        Err(error) => return Err(Error::other(error)),
        Ok(port) => match local_quota(port.parse().map_err(Error::other)?).await {
            Ok(bytes) => bytes,
            Err(error) => {
                log::event("warn", "quota lookup", &[("error", &error)]);
                return Ok(Response::text(Status::BAD_GATEWAY, "Quota unavailable\n"));
            }
        },
    };
    let mut sizes = app.store.sizes().await;
    let body = blocking::spawn(move || {
        sizes.sort_unstable();
        let count = sizes.len();
        let median = sizes.get(count / 2).copied().unwrap_or(0);
        format!(r#"{{"count":{count},"upper_median_bytes":{median},"quota_bytes":{quota}}}"#)
    })
    .await
    .map_err(Error::other)?;
    Ok(Response::new(Status::OK)
        .header("Content-Type", "application/json")?
        .body(body))
}

async fn metrics(app: &App) -> String {
    let (pastes, bytes) = app.store.totals().await;
    let mut extra = vec![
        ("demo_pastes", pastes as u64),
        ("demo_paste_bytes", bytes),
        ("demo_chat_members", app.room.members() as u64),
        ("demo_hooks_pending", app.pending.remaining() as u64),
        ("demo_polling_workers", app.polling as u64),
        ("ritsu_tasks", app.spawner.outstanding_tasks() as u64),
    ];
    // Both supported systems list the descriptors of the caller here.
    let fds = ritsu::fs::FileSystem::shared().read_dir("/dev/fd").await;
    if let Ok(fds) = fds {
        extra.push(("process_open_fds", fds.len() as u64));
    }
    app.metrics.render(&extra)
}

async fn upload<S: AsyncRead + AsyncWrite + PollRead + PollWrite>(
    app: &App,
    exchange: &mut Exchange<S>,
    name: String,
) -> Result<Status, Error> {
    let mut upload = app.store.upload().await?;
    let stored = match receive(app, exchange, &mut upload).await {
        Ok(Ok(())) => upload.commit(name.clone()).await,
        Ok(Err(refused)) => {
            upload.abandon().await;
            Err(refused)
        }
        Err(Error::BodyTooLarge) => {
            upload.abandon().await;
            // The request facade has already sent 413.
            #[cfg(feature = "unstable-h2")]
            return Ok(Status::CONTENT_TOO_LARGE);
            #[cfg(not(feature = "unstable-h2"))]
            Err(Refused::TooLarge)
        }
        Err(error) => {
            upload.abandon().await;
            return Err(error);
        }
    };
    let response = match stored {
        Ok((entry, replaced)) => {
            if let Some(queue) = &app.queue {
                let job = Job {
                    path: app.store.path(&name),
                    size: entry.size,
                    request: log::REQUEST.get(),
                    pending: app.pending.worker(),
                    name: name.clone(),
                };
                // A full queue delays uploads instead of skipping commands.
                let _ = queue.send(job).await;
            }
            let status = if replaced {
                Status::OK
            } else {
                Status::CREATED
            };
            Response::text(status, format!("{name}\n"))
                .header("Location", format!("/pastes/{name}"))?
                .header("ETag", format!("\"{}\"", entry.version))?
        }
        Err(Refused::TooLarge) => {
            Response::text(Status::CONTENT_TOO_LARGE, "The paste is too large\n")
        }
        Err(Refused::Full) => Response::text(Status::INSUFFICIENT_STORAGE, "The store is full\n"),
        Err(Refused::Io(error)) => {
            log::event("error", "cannot store a paste", &[("error", &error)]);
            Response::text(Status::INTERNAL_SERVER_ERROR, "The paste was not stored\n")
        }
    };
    reply(exchange, response).await
}

/// Copy the request body. The outer error concerns the connection.
async fn receive<S: AsyncRead + AsyncWrite + PollRead + PollWrite>(
    app: &App,
    exchange: &mut Exchange<S>,
    upload: &mut Upload,
) -> Result<Result<(), Refused>, Error> {
    let mut piece = vec![0; PIECE];
    loop {
        let n = exchange.read(&mut piece).await?;
        if n == 0 {
            return Ok(Ok(()));
        }
        app.metrics.bytes_in.add(n as u64);
        if let Err(refused) = upload.write(&piece[..n]).await {
            return Ok(Err(refused));
        }
    }
}

async fn download<S: AsyncRead + AsyncWrite + PollRead + PollWrite>(
    app: &App,
    exchange: &mut Exchange<S>,
    name: &str,
) -> Result<Status, Error> {
    let Some((mut file, entry)) = app.store.get(name).await? else {
        return reply(
            exchange,
            Response::text(Status::NOT_FOUND, "No such paste\n"),
        )
        .await;
    };
    let mut headers = Headers::new();
    common(&mut headers)?;
    let etag = format!("\"{}\"", entry.version);
    headers.set("ETag", &etag)?;
    if exchange
        .request()
        .headers
        .matches_etag("if-none-match", &etag)
    {
        exchange
            .respond(Response {
                status: Status::NOT_MODIFIED,
                headers,
                body: Vec::new(),
            })
            .await?;
        return Ok(Status::NOT_MODIFIED);
    }
    headers.set("Content-Type", "application/octet-stream")?;
    exchange
        .start(Status::OK, headers, Some(entry.size))
        .await?;
    if !matches!(exchange.request().method, Method::Head) {
        let mut piece = vec![0; PIECE];
        loop {
            let n = AsyncRead::read(&mut file, &mut piece).await?;
            if n == 0 {
                break;
            }
            exchange.write(&piece[..n]).await?;
            app.metrics.bytes_out.add(n as u64);
        }
    }
    // Reports a file that someone else truncated.
    exchange.finish().await?;
    Ok(Status::OK)
}
