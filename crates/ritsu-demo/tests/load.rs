//! Mixed load on the real binary, with every byte verified.
//!
//! RITSU_DEMO_SECONDS sets the length of the main phase, RITSU_DEMO_CLIENTS
//! the number of paste and chat clients of each kind, RITSU_DEMO_RESTARTS
//! how often the server is stopped under load.
#![cfg(unix)]
mod common;

use common::{metric, read, Server, Site, Web};
use ritsu::{
    future::{either, join, Either},
    io::{AsyncRead, AsyncWrite, SocketBuilder, TcpStream},
    runtime::JoinSet,
    stream::unfold,
    sync::CancellationToken,
    time::{sleep, timeout, RandomSource, SplitMix64},
    Runtime,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    Body, Error,
};
use ritsu_tls::{rustls::pki_types::ServerName, Connector, Transport};
use ritsu_ws::{
    handshake::{ClientRequest, ServerOptions},
    CloseCode, Config, Message, WebSocket,
};
use std::{
    collections::HashMap,
    future::Future,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(60);
const DRAIN: Duration = Duration::from_secs(10);

struct Progress(Mutex<Last>);

struct Last {
    step: &'static str,
    since: Instant,
    local: Option<SocketAddr>,
    connection: usize,
    last_text: Option<Instant>,
}

impl Progress {
    fn mark(&self, step: &'static str) {
        let mut last = self.0.lock().unwrap();
        last.step = step;
        last.since = Instant::now();
    }

    fn connecting(&self) {
        let mut last = self.0.lock().unwrap();
        last.step = "TCP connect";
        last.since = Instant::now();
        last.connection += 1;
        last.local = None;
        last.last_text = None;
    }

    fn connected(&self, stream: &TcpStream) {
        self.0.lock().unwrap().local = stream.local_addr().ok();
    }

    fn text(&self) {
        self.0.lock().unwrap().last_text = Some(Instant::now());
    }
}

/// Bytes that name their own seed and length, so that any mixture of two
/// bodies and any truncation is detected without knowing what was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Content {
    seed: u64,
    len: usize,
}

impl Content {
    fn random(random: &mut SplitMix64, max: u64) -> Self {
        Self {
            seed: random.next_u64(),
            len: (random.next_u64() % max) as usize,
        }
    }

    fn bytes(self) -> Vec<u8> {
        let mut out = format!("{} {}\n", self.seed, self.len).into_bytes();
        let end = out.len() + self.len;
        let mut random = SplitMix64::new(self.seed);
        while out.len() < end {
            out.extend(random.next_u64().to_le_bytes());
        }
        out.truncate(end);
        out
    }

    fn verify(bytes: &[u8]) -> Self {
        let line = bytes.split(|b| *b == b'\n').next().unwrap();
        let line = std::str::from_utf8(line).expect("a header line");
        let (seed, len) = line.split_once(' ').expect("two numbers");
        let content = Self {
            seed: seed.parse().unwrap(),
            len: len.parse().unwrap(),
        };
        assert!(bytes == content.bytes(), "corrupt body of {content:?}");
        content
    }
}

/// What the server may hold under a name. The last entry was acknowledged
/// unless a request was cut off by the shutdown.
type Model = HashMap<String, Vec<Option<Content>>>;

#[derive(Default)]
struct Counts {
    /// The server's id of each acknowledged upload.
    uploads: Mutex<Vec<String>>,
    downloads: AtomicU64,
    messages: AtomicU64,
    disconnects: AtomicU64,
    lags: AtomicU64,
}

struct Ctl {
    http: SocketAddr,
    https: SocketAddr,
    /// Finish the current operation and return.
    stop: CancellationToken,
    /// The server was told to stop, so failures are expected.
    draining: AtomicBool,
    connector: Connector,
    counts: Counts,
}

impl Ctl {
    fn url(&self, secure: bool, name: &str) -> String {
        if secure {
            format!("https://localhost:{}/pastes/{name}", self.https.port())
        } else {
            format!("http://{}/pastes/{name}", self.http)
        }
    }

    /// Pass a failure of the shutdown on and panic on any other.
    fn accept<T, E: std::fmt::Debug>(&self, result: Result<T, E>, what: &str) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(_) if self.draining.load(SeqCst) => None,
            Err(error) => panic!("{what}: {error:?}"),
        }
    }

    fn uploaded(&self, headers: &Headers) {
        let id = headers.get_only("x-request-id").expect("a request id");
        self.counts.uploads.lock().unwrap().push(id.to_owned());
    }

    /// Sleep unless stopped.
    async fn pause(&self, millis: u64) -> bool {
        let pause = sleep(Duration::from_millis(millis));
        matches!(
            either(self.stop.cancelled(), pause).await,
            Either::Right(())
        )
    }
}

/// Every request has a deadline, so a stall fails the test.
async fn request(
    web: &Web,
    method: Method,
    url: &str,
    body: Body,
) -> Result<(Status, Headers, Vec<u8>), Error> {
    let whole = async {
        let mut response = web.request(method, url, Headers::new(), body).await?;
        let body = response.read_to_end(64 << 20).await?;
        Ok((
            response.head().status,
            response.head().headers.clone(),
            body,
        ))
    };
    timeout(LIMIT, whole)
        .await
        .unwrap_or_else(|_| panic!("{url} stalled"))
}

/// Send pieces with pauses in between.
fn streamed(data: Vec<u8>, piece: usize, pause: Duration, length: bool) -> Body {
    let len = length.then_some(data.len() as u64);
    Body::stream(
        len,
        unfold((data, 0), move |(data, at)| async move {
            if at == data.len() {
                return None;
            }
            if !pause.is_zero() {
                sleep(pause).await;
            }
            let end = data.len().min(at + piece);
            Some((Ok(data[at..end].to_vec()), (data, end)))
        }),
    )
}

/// Owns some names and shares others with all clients of this kind.
async fn pastes(ctl: Arc<Ctl>, web: Web, id: usize, seed: u64, progress: Arc<Progress>) -> Model {
    let secure = id % 2 == 1;
    let mut random = SplitMix64::new(seed);
    let mut model = Model::new();
    while !ctl.stop.is_cancelled() {
        let name = format!("own-{id}-{}", random.next_u64() % 8);
        let url = ctl.url(secure, &name);
        let shared = ctl.url(secure, &format!("shared-{}", random.next_u64() % 4));
        let known = model.get(&name).and_then(|all| *all.last().unwrap());
        let max = if random.next_u64() % 8 == 0 {
            1 << 20
        } else {
            48 << 10
        };
        match random.next_u64() % 100 {
            0..45 => {
                let content = Content::random(&mut random, max);
                let data = content.bytes();
                let body = match random.next_u64() % 3 {
                    0 => {
                        progress.mark("PUT fixed paste");
                        data.into()
                    }
                    n => {
                        progress.mark("PUT streamed paste");
                        streamed(data, 9000, Duration::ZERO, n == 1)
                    }
                };
                model
                    .entry(name)
                    .or_insert_with(|| vec![None])
                    .push(Some(content));
                let result = request(&web, Method::Put, &url, body).await;
                let Some((status, headers, _)) = ctl.accept(result, "put") else {
                    return model;
                };
                let expected = [Status::OK, Status::CREATED][usize::from(known.is_none())];
                assert_eq!(status, expected);
                ctl.uploaded(&headers);
                model.insert(
                    url[url.rfind('/').unwrap() + 1..].into(),
                    vec![Some(content)],
                );
            }
            45..75 => {
                progress.mark("GET paste");
                let result = request(&web, Method::Get, &url, Body::empty()).await;
                let Some((status, _, body)) = ctl.accept(result, "get") else {
                    return model;
                };
                assert_eq!(status == Status::OK, known.is_some(), "{name}: {status:?}");
                if let Some(known) = known {
                    assert_eq!(Content::verify(&body), known);
                    ctl.counts.downloads.fetch_add(1, SeqCst);
                }
            }
            75..80 => {
                progress.mark("HEAD paste");
                let result = request(&web, Method::Head, &url, Body::empty()).await;
                let Some((status, headers, body)) = ctl.accept(result, "head") else {
                    return model;
                };
                assert!(body.is_empty());
                assert_eq!(status == Status::OK, known.is_some());
                if let Some(known) = known {
                    let length = known.bytes().len().to_string();
                    assert_eq!(headers.get_only("content-length"), Some(&*length));
                }
            }
            80..85 => {
                model
                    .entry(name.clone())
                    .or_insert_with(|| vec![None])
                    .push(None);
                progress.mark("DELETE paste");
                let result = request(&web, Method::Delete, &url, Body::empty()).await;
                let Some((status, ..)) = ctl.accept(result, "delete") else {
                    return model;
                };
                assert_eq!(status == Status::NO_CONTENT, known.is_some());
                model.insert(name, vec![None]);
            }
            85..90 => {
                let body = Content::random(&mut random, max).bytes().into();
                progress.mark("PUT shared paste");
                let result = request(&web, Method::Put, &shared, body).await;
                let Some((status, headers, _)) = ctl.accept(result, "shared put") else {
                    return model;
                };
                assert!(status == Status::OK || status == Status::CREATED);
                ctl.uploaded(&headers);
            }
            90..97 => {
                progress.mark("GET shared paste");
                let result = request(&web, Method::Get, &shared, Body::empty()).await;
                let Some((status, _, body)) = ctl.accept(result, "shared get") else {
                    return model;
                };
                if status == Status::OK {
                    Content::verify(&body);
                    ctl.counts.downloads.fetch_add(1, SeqCst);
                } else {
                    assert_eq!(status, Status::NOT_FOUND);
                }
            }
            _ => {
                let bad = ctl.url(secure, "..%2f..%2fetc%2fpasswd");
                progress.mark("GET bad name");
                let result = request(&web, Method::Get, &bad, Body::empty()).await;
                let Some((status, ..)) = ctl.accept(result, "bad name") else {
                    return model;
                };
                assert_eq!(status, Status::BAD_REQUEST);
            }
        }
    }
    model
}

/// Uploads and downloads slowly. Every round also stores a paste for which
/// the command hangs.
async fn slow(ctl: Arc<Ctl>, web: Web, round: usize, progress: Arc<Progress>) -> Model {
    let mut random = SplitMix64::new(3);
    let mut model = Model::new();
    let name = format!("big-{round}");
    let url = ctl.url(true, &name);
    while !ctl.stop.is_cancelled() {
        let mut content = Content::random(&mut random, 1 << 20);
        content.len += 1 << 20;
        let body = streamed(content.bytes(), 128 << 10, Duration::from_millis(20), true);
        let big = model.entry(name.clone()).or_insert_with(|| vec![None]);
        big.push(Some(content));
        progress.mark("PUT slow streamed paste");
        let result = request(&web, Method::Put, &url, body).await;
        let Some((_, headers, _)) = ctl.accept(result, "slow put") else {
            return model;
        };
        *big = vec![Some(content)];
        ctl.uploaded(&headers);

        let download = async {
            progress.mark("GET slow response head");
            let mut response = web.get(&url).await?;
            let (mut body, mut piece) = (Vec::new(), vec![0; 32 << 10]);
            loop {
                progress.mark("GET slow response body");
                let n = response.read(&mut piece).await?;
                if n == 0 {
                    return Ok::<_, Error>(body);
                }
                body.extend_from_slice(&piece[..n]);
                progress.mark("slow download timer");
                sleep(Duration::from_millis(5)).await;
            }
        };
        let body = timeout(LIMIT, download).await.expect("slow get stalled");
        let Some(body) = ctl.accept(body, "slow get") else {
            return model;
        };
        assert_eq!(Content::verify(&body), content);
        ctl.counts.downloads.fetch_add(1, SeqCst);

        let hang = ctl.url(true, "hang");
        progress.mark("PUT hang paste");
        let result = request(&web, Method::Put, &hang, "x".into()).await;
        let Some((_, headers, _)) = ctl.accept(result, "hang") else {
            return model;
        };
        ctl.uploaded(&headers);
        progress.mark("slow pause");
        ctl.pause(300).await;
    }
    model
}

/// Leaves in the middle of everything.
async fn rude(ctl: Arc<Ctl>, round: usize, progress: Arc<Progress>) -> Model {
    let mut random = SplitMix64::new(4);
    let host = ctl.http;
    loop {
        progress.mark("rude pause");
        if !ctl.pause(150).await {
            break;
        }
        let result = async {
            progress.connecting();
            let mut stream = TcpStream::connect(host).await?;
            progress.connected(&stream);
            let head = match random.next_u64() % 4 {
                0 => format!(
                    "PUT /pastes/never HTTP/1.1\r\nHost: {host}\r\nContent-Length: 900000\r\n\r\n"
                ),
                1 => format!("GET /pastes/big-{round} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
                2 => "GET /pas".to_owned(),
                _ => {
                    let request = ClientRequest::new(host.to_string(), "/chat?name=rude");
                    progress.mark("WebSocket upgrade");
                    let socket = ritsu_ws::connect(stream, &request, Config::default()).await;
                    // Draining explains a refusal, nothing else does.
                    return socket.map(drop).map_err(std::io::Error::other);
                }
            };
            progress.mark("write partial request");
            stream.write_all(head.as_bytes()).await?;
            if head.starts_with("PUT") {
                progress.mark("write partial upload");
                stream.write_all(&[b'x'; 200_000]).await?;
            } else if head.contains("big") {
                progress.mark("read prefix of download");
                stream.read(&mut [0; 1000]).await?;
            }
            Ok(())
        };
        let result = timeout(LIMIT, result).await.expect("a connection stalled");
        if ctl.accept(result, "rude client").is_none() {
            break;
        }
        ctl.counts.disconnects.fetch_add(1, SeqCst);
    }
    Model::new()
}

/// Verify the order and content of a conversation.
#[derive(Default)]
struct Listener {
    sequence: Option<u64>,
    skipped: u64,
    /// The next number of each author.
    authors: HashMap<String, u64>,
}

fn line(author: &str, n: u64) -> String {
    let filler = author.repeat((n * 7919 % 200) as usize);
    format!("{n} {filler}")
}

impl Listener {
    /// Return the author and number of a message.
    fn check(&mut self, text: &str) -> Option<(String, u64)> {
        let (kind, rest) = text.split_once(' ').unwrap();
        match kind {
            "here" => assert!(rest.split(' ').count() > 1, "{text}"),
            "lagged" => {
                self.skipped += rest.parse::<u64>().unwrap();
                // Any author can have written the lost messages.
                self.authors.clear();
            }
            "msg" => {
                let mut parts = rest.splitn(3, ' ');
                let sequence: u64 = parts.next().unwrap().parse().unwrap();
                let (author, body) = (parts.next().unwrap(), parts.next().unwrap());
                let n: u64 = body.split(' ').next().unwrap().parse().unwrap();
                assert_eq!(body, line(author, n));
                if let Some(last) = self.sequence {
                    assert_eq!(sequence, last + 1 + self.skipped, "gap or reordering");
                }
                if let Some(next) = self.authors.get(author) {
                    assert_eq!(n, *next, "{author}");
                }
                self.sequence = Some(sequence);
                self.skipped = 0;
                self.authors.insert(author.to_owned(), n + 1);
                return Some((author.to_owned(), n));
            }
            _ => panic!("unknown line {text}"),
        }
        None
    }
}

async fn chat(ctl: Arc<Ctl>, id: usize, name: String, progress: Arc<Progress>) -> Model {
    progress.connecting();
    if id % 2 == 0 {
        let stream = TcpStream::connect(ctl.http).await;
        let Some(stream) = ctl.accept(stream, "chat connect") else {
            return Model::new();
        };
        progress.connected(&stream);
        let host = ctl.http.to_string();
        converse(ctl, stream, host, name, &progress).await;
    } else {
        let secure = async {
            let stream = TcpStream::connect(ctl.https).await?;
            progress.connected(&stream);
            progress.mark("TLS handshake");
            let server = ServerName::try_from("localhost").unwrap();
            ctl.connector.connect(server, stream).await
        };
        let Some(stream) = ctl.accept(secure.await, "chat handshake") else {
            return Model::new();
        };
        let host = format!("localhost:{}", ctl.https.port());
        converse(ctl, stream, host, name, &progress).await;
    }
    Model::new()
}

async fn converse<S>(ctl: Arc<Ctl>, stream: S, host: String, name: String, progress: &Progress)
where
    S: Transport + AsyncRead + AsyncWrite,
{
    let request = ClientRequest::new(host, format!("/chat?name={name}"));
    progress.mark("WebSocket upgrade");
    let socket = ritsu_ws::connect(stream, &request, Config::default());
    let socket: Option<WebSocket<S>> = ctl.accept(socket.await, "chat upgrade");
    let Some(socket) = socket else { return };
    let (mut receiver, mut sender) = socket.into_split(S::into_halves);
    let sent = AtomicU64::new(0);
    let finished = AtomicBool::new(false);
    let talk = async {
        loop {
            progress.mark("chat pause / receive");
            if !ctl.pause(5).await {
                break;
            }
            progress.mark("chat send");
            let text = line(&name, sent.load(SeqCst));
            if ctl
                .accept(sender.send(text.as_str()).await, "chat send")
                .is_none()
            {
                return;
            }
            sent.fetch_add(1, SeqCst);
        }
        // Everything must come back before the end.
        let text = line(&name, sent.load(SeqCst));
        finished.store(true, SeqCst);
        progress.mark("last chat send");
        ctl.accept(sender.send(text.as_str()).await, "last send");
        progress.mark("wait for last echo");
    };
    let listen = async {
        let mut listener = Listener::default();
        loop {
            let message = timeout(LIMIT, receiver.recv()).await;
            let message = message.expect("no message for a minute");
            match ctl.accept(message, "chat receive") {
                Some(Some(Message::Text(text))) => {
                    progress.text();
                    if text.starts_with("lagged") {
                        ctl.counts.lags.fetch_add(1, SeqCst);
                    }
                    if let Some((author, n)) = listener.check(&text) {
                        ctl.counts.messages.fetch_add(1, SeqCst);
                        if author == name && finished.load(SeqCst) && n == sent.load(SeqCst) {
                            return true;
                        }
                    }
                }
                Some(None) => {
                    assert!(ctl.draining.load(SeqCst), "the server left early");
                    let close = receiver.peer_close().expect("a close frame");
                    assert_eq!(close.code(), CloseCode::GOING_AWAY);
                    return false;
                }
                Some(other) => panic!("unexpected {other:?}"),
                None => return false,
            }
        }
    };
    let ((), complete) = join(talk, listen).await;
    if complete {
        progress.mark("WebSocket close");
        let closed = receiver.close(CloseCode::NORMAL).await;
        ctl.accept(closed, "chat close");
    }
}

/// Reads nothing for long periods. The server may skip messages for it or
/// disconnect it, but what arrives must be in order.
async fn sleepy(ctl: Arc<Ctl>, progress: Arc<Progress>) -> Model {
    let mut round = 0;
    while !ctl.stop.is_cancelled() {
        round += 1;
        let small = SocketBuilder::new().recv_buffer_size(4096);
        progress.connecting();
        let Some(stream) = ctl.accept(small.connect(ctl.http).await, "sleepy connect") else {
            break;
        };
        progress.connected(&stream);
        let request = ClientRequest::new(ctl.http.to_string(), format!("/chat?name=sleepy{round}"));
        progress.mark("WebSocket upgrade");
        let socket = ritsu_ws::connect(stream, &request, Config::default()).await;
        let Some(mut socket) = ctl.accept(socket, "sleepy handshake") else {
            break;
        };
        let mut listener = Listener::default();
        for _ in 0..3 {
            progress.mark("sleepy pause");
            ctl.pause(1500).await;
            let start = Instant::now();
            let mut texts = 0;
            for _ in 0..500 {
                // Each text renews the limit, so a slow backlog could last for minutes.
                if ctl.stop.is_cancelled() {
                    break;
                }
                progress.mark("sleepy receive (1s limit)");
                match timeout(Duration::from_secs(1), socket.recv()).await {
                    Ok(Ok(Some(Message::Text(text)))) => {
                        progress.text();
                        texts += 1;
                        if text.starts_with("lagged") {
                            ctl.counts.lags.fetch_add(1, SeqCst);
                        }
                        listener.check(&text);
                    }
                    _ => break,
                }
            }
            // Usually milliseconds.
            if start.elapsed() > Duration::from_secs(5) {
                println!(
                    "slow: sleepy{round}, {texts} texts in {:?}",
                    start.elapsed()
                );
            }
        }
    }
    Model::new()
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |text| text.parse().unwrap())
}

struct Clients {
    round: usize,
    tasks: JoinSet<(usize, Model)>,
    pending: Vec<Option<(String, Arc<Progress>)>>,
}

impl Clients {
    fn new(runtime: &Runtime, round: usize) -> Self {
        Self {
            round,
            tasks: runtime.join_set(),
            pending: Vec::new(),
        }
    }

    fn start<F: Future<Output = Model> + Send + 'static>(
        &mut self,
        name: String,
        run: impl FnOnce(Arc<Progress>) -> F,
    ) {
        let index = self.pending.len();
        let progress = Arc::new(Progress(Mutex::new(Last {
            step: "not started",
            since: Instant::now(),
            local: None,
            connection: 0,
            last_text: None,
        })));
        let task = run(progress.clone());
        self.pending.push(Some((name, progress.clone())));
        self.tasks
            .spawn(async move {
                let model = task.await;
                progress.mark("returned, not joined");
                (index, model)
            })
            .map_err(|_| "full")
            .unwrap();
    }

    async fn join(&mut self, limit: Duration) -> Result<Model, String> {
        let mut model = Model::new();
        let all = async {
            while let Some((_, result)) = self.tasks.join_next().await {
                let (index, result) = result.unwrap_or_else(|error| panic!("{error}"));
                self.pending[index] = None;
                model.extend(result);
            }
        };
        if timeout(limit, all).await.is_ok() {
            return Ok(model);
        }
        use std::fmt::Write;
        let mut report = format!("clients did not end in round {}:", self.round);
        for (name, progress) in self.pending.iter().flatten() {
            let last = progress.0.lock().unwrap();
            write!(
                report,
                "\n{name}: {}, for {:?}; connection {}, local {:?}, last text {:?} ago",
                last.step,
                last.since.elapsed(),
                last.connection,
                last.local,
                last.last_text.map(|at| at.elapsed()),
            )
            .unwrap();
        }
        Err(report)
    }
}

/// Start every kind of client.
fn launch(runtime: &Runtime, site: &Site, ctl: &Arc<Ctl>, round: usize) -> Clients {
    let mut clients = Clients::new(runtime, round);
    for id in 0..env("RITSU_DEMO_CLIENTS", 4) as usize {
        // Each round has its own names, so no model depends on another one.
        let id = round * 1000 + id;
        let scheme = if id % 2 == 0 { "HTTP" } else { "HTTPS" };
        clients.start(format!("pastes-{id} ({scheme})"), |progress| {
            pastes(ctl.clone(), site.web(), id, id as u64, progress)
        });
        let name = format!("chat-{id}-{round}");
        clients.start(format!("{name} ({scheme})"), |progress| {
            chat(ctl.clone(), id, name, progress)
        });
    }
    clients.start("slow (HTTPS)".into(), |progress| {
        slow(ctl.clone(), site.web(), round, progress)
    });
    clients.start("rude (HTTP)".into(), |progress| {
        rude(ctl.clone(), round, progress)
    });
    clients.start("sleepy (HTTP)".into(), |progress| {
        sleepy(ctl.clone(), progress)
    });
    clients
}

async fn finish(mut clients: Clients, web: &Web, server: &Server) -> Model {
    match clients.join(LIMIT * 2).await {
        Ok(model) => model,
        Err(pending) => {
            // Sample the server before dropping the set aborts the unjoined clients.
            eprintln!("{pending}");
            let url = server.url(false, "/metrics");
            let sample = timeout(Duration::from_secs(2), async {
                let mut response = web.get(&url).await?;
                response.read_to_end(64 << 10).await
            })
            .await;
            match sample {
                Ok(Ok(page)) => eprintln!(
                    "server at client timeout:\n{}",
                    String::from_utf8_lossy(&page)
                ),
                other => eprintln!("server metrics unavailable: {other:?}"),
            }
            panic!("{pending}");
        }
    }
}

fn control(site: &Site, server: &Server) -> Arc<Ctl> {
    Arc::new(Ctl {
        http: server.http,
        https: server.https,
        stop: CancellationToken::new(),
        draining: AtomicBool::new(false),
        connector: Connector::new(Arc::new(site.tls())),
        counts: Counts::default(),
    })
}

#[derive(Debug)]
struct Sample {
    fds: u64,
    memory: u64,
}

/// Wait until only the probe itself is left, then measure.
async fn settle(web: &Web, server: &Server, site: &Site, base: Option<&Sample>) -> Sample {
    let end = Instant::now() + LIMIT;
    loop {
        let url = server.url(false, "/metrics");
        let result = request(web, Method::Get, &url, Body::empty()).await;
        let page = String::from_utf8(result.unwrap().2).unwrap();
        let fds = metric(&page, "process_open_fds");
        let quiet = metric(&page, "demo_connections") == 1
            && metric(&page, "demo_active_requests") == 1
            && metric(&page, "demo_chat_members") == 0
            && metric(&page, "demo_hooks_pending") == 0
            && metric(&page, "demo_hooks_running") == 0
            // This connection, the log, the janitor and four hook runners.
            && metric(&page, "ritsu_tasks") <= 7
            && std::fs::read_dir(site.data().join("tmp")).unwrap().count() == 0;
        if quiet && base.is_none_or(|base| fds <= base.fds) {
            assert_eq!(metric(&page, "demo_hooks_failed_total"), 0);
            assert_eq!(metric(&page, "demo_log_dropped_total"), 0);
            assert_eq!(metric(&page, "demo_responses_total{class=\"5\"}"), 0);
            return Sample {
                fds,
                memory: server.memory(),
            };
        }
        assert!(Instant::now() < end, "not idle, base {base:?}: {page}");
        sleep(Duration::from_millis(50)).await;
    }
}

/// A field of a log line. No value in these lines contains a quote.
fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = line.split_once(&format!("\"{name}\":\""))?;
    rest.split('"').next()
}

/// Match the commands in the log with the uploads that clients know about, by
/// request. Return how many succeeded and were killed for each name.
fn commands(server: &Server, count: u64, uploads: &[String]) -> HashMap<String, (u64, u64)> {
    let end = Instant::now() + LIMIT;
    let log = loop {
        let log = read(&server.log);
        let is_command = |line: &&str| field(line, "message") == Some("hook");
        // The log is written in the background.
        if log.lines().filter(is_command).count() as u64 >= count {
            break log;
        }
        assert!(Instant::now() < end, "the log lacks commands");
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut known: HashMap<_, i64> = HashMap::new();
    for id in uploads {
        *known.entry(id.as_str()).or_default() += 1;
    }
    let mut outcomes: HashMap<String, (u64, u64)> = HashMap::new();
    for line in log.lines().filter(|l| field(l, "message") == Some("hook")) {
        *known.entry(field(line, "request").unwrap()).or_default() -= 1;
        let counts = outcomes.entry(field(line, "paste").unwrap().to_owned());
        let (ok, killed) = counts.or_default();
        if field(line, "outcome").unwrap().starts_with("killed") {
            *killed += 1;
        } else {
            *ok += 1;
        }
    }
    known.retain(|_, balance| *balance != 0);
    if !known.is_empty() {
        // Show what else happened on the connections of these requests.
        let peers: Vec<_> = log
            .lines()
            .filter(|l| field(l, "request").is_some_and(|id| known.contains_key(id)))
            .filter_map(|l| field(l, "peer"))
            .collect();
        for line in log.lines() {
            let concerned = field(line, "request").is_some_and(|id| known.contains_key(id));
            if concerned || field(line, "peer").is_some_and(|peer| peers.contains(&peer)) {
                eprintln!("{}{line}", if concerned { "> " } else { "  " });
            }
        }
        panic!("acknowledged uploads minus commands, by request: {known:?}");
    }
    outcomes
}

fn load(workers: &str) {
    let seconds = env("RITSU_DEMO_SECONDS", 5);
    let site = Site::new();
    let hook = site.root.join("hook.sh");
    let done = site.root.join("hooks");
    std::fs::write(
        &hook,
        "[ \"$PASTE_NAME\" = hang ] && exec sleep 60\necho \"$PASTE_NAME $PASTE_SIZE ${2##*/}\" >> \"$1\"\n",
    )
    .unwrap();
    let drain = DRAIN.as_millis().to_string();
    let args = [
        "--workers",
        workers,
        "--rate",
        "0",
        "--compact-ms",
        "250",
        "--chaos-compact",
        "5",
        "--hook",
        "/bin/sh",
        "--hook-arg",
        hook.to_str().unwrap(),
        "--hook-arg",
        done.to_str().unwrap(),
        "--hook-timeout-ms",
        "500",
        "--hook-jobs",
        "4",
        "--drain-ms",
        &drain,
    ];
    let mut server = site.start(&args);
    let runtime = Runtime::new(4, 256).unwrap();
    let probe = site.web();
    let (mut model, uploads) = runtime.block_on(async {
        // Fill caches and pools first, then compare against that state.
        let warm = control(&site, &server);
        let tasks = launch(&runtime, &site, &warm, 1);
        sleep(Duration::from_secs(2)).await;
        warm.stop.cancel();
        let mut model = finish(tasks, &probe, &server).await;
        let base = settle(&probe, &server, &site, None).await;
        println!("{workers}: warm {base:?}");

        let ctl = control(&site, &server);
        let tasks = launch(&runtime, &site, &ctl, 2);
        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end {
            let left = end.saturating_duration_since(Instant::now());
            sleep(left.min(Duration::from_secs(30))).await;
            println!(
                "{:?} left, {} KiB",
                end - Instant::now().min(end),
                server.memory()
            );
        }
        ctl.stop.cancel();
        model.extend(finish(tasks, &probe, &server).await);
        let after = settle(&probe, &server, &site, Some(&base)).await;
        let counts = &ctl.counts;
        println!(
            "{workers}: after {after:?}, {} uploads, {} downloads, {} messages, \
             {} disconnects, {} lags",
            counts.uploads.lock().unwrap().len(),
            counts.downloads.load(SeqCst),
            counts.messages.load(SeqCst),
            counts.disconnects.load(SeqCst),
            counts.lags.load(SeqCst),
        );
        // Allocators keep some of the peak, but a leak grows with the run.
        assert!(
            after.memory < base.memory + 48 * 1024,
            "memory grew from {base:?} to {after:?}"
        );
        let mut uploads = std::mem::take(&mut *warm.counts.uploads.lock().unwrap());
        uploads.append(&mut counts.uploads.lock().unwrap());
        (model, uploads)
    });

    let page = runtime.block_on(async {
        let url = server.url(true, "/metrics");
        let result = request(&probe, Method::Get, &url, Body::empty()).await;
        String::from_utf8(result.unwrap().2).unwrap()
    });
    // Exactly one command for each acknowledged paste.
    let (ok, killed) = (
        metric(&page, "demo_hooks_ok_total"),
        metric(&page, "demo_hooks_killed_total"),
    );
    assert!(killed > 0);
    let outcomes = commands(&server, ok + killed, &uploads);
    // A command that was killed may have written its line before.
    let lines = read(&done);
    let mut written: HashMap<_, u64> = HashMap::new();
    for line in lines.lines() {
        *written.entry(line.split(' ').next().unwrap()).or_default() += 1;
    }
    assert!(written.keys().all(|name| outcomes.contains_key(*name)));
    for (name, (ok, killed)) in &outcomes {
        let written = written.get(&**name).copied().unwrap_or(0);
        assert!(
            (*ok..=ok + killed).contains(&written),
            "{name}: {written} lines, {ok} commands succeeded, {killed} were killed"
        );
    }
    for line in lines.lines() {
        let words: Vec<_> = line.split(' ').collect();
        assert_eq!(words[0], words[2], "name and path differ: {line}");
    }
    assert!(metric(&page, "demo_janitor_starts_total") > 1, "{page}");

    for cycle in 0..env("RITSU_DEMO_RESTARTS", 2) {
        // Stop under load, each time at another moment.
        let ctl = control(&site, &server);
        let tasks = launch(&runtime, &site, &ctl, 3 + cycle as usize);
        let delay = 100 + cycle * 700 % 1900;
        runtime.block_on(sleep(Duration::from_millis(delay)));
        ctl.draining.store(true, SeqCst);
        let start = Instant::now();
        server.signal("-TERM");
        let status = server.wait(DRAIN + Duration::from_secs(2));
        let took = start.elapsed();
        ctl.stop.cancel();
        model.extend(runtime.block_on(finish(tasks, &probe, &server)));
        assert_eq!(status.code(), Some(0), "{}", read(&server.log));

        // Everything acknowledged is there after a restart.
        server = site.start(&args);
        let verify = async {
            for (name, allowed) in &model {
                let url = server.url(false, &format!("/pastes/{name}"));
                let result = request(&probe, Method::Get, &url, Body::empty()).await;
                let (status, _, body) = result.unwrap();
                let found = (status == Status::OK).then(|| Content::verify(&body));
                assert!(
                    allowed.contains(&found),
                    "{name}: {found:?}, not {allowed:?}"
                );
            }
        };
        runtime.block_on(verify);
        println!(
            "{workers}: stopped after {delay} ms in {took:?}, verified {} names",
            model.len()
        );
    }
    server.signal("-INT");
    assert_eq!(server.wait(DRAIN).code(), Some(0));
    runtime.shutdown();
}

#[test]
fn client_timeout_reports_the_unjoined_client() {
    let runtime = Runtime::new(2, 16).unwrap();
    let mut clients = Clients::new(&runtime, 7);
    clients.start("sleepy (HTTP)".into(), |progress| {
        progress.mark("sleepy receive (1s limit)");
        std::future::pending()
    });
    let report = runtime.block_on(clients.join(Duration::ZERO)).unwrap_err();
    println!("{report}");
    assert!(report.contains("clients did not end in round 7:"));
    assert!(report.contains("sleepy (HTTP): sleepy receive (1s limit)"));
    drop(clients);
    runtime.shutdown();
}

/// Each text renews the limit of a receive. A backlog that arrives slowly, also after the server has
/// left, must not hold the client for up to 1500 receives.
#[test]
fn a_slow_backlog_does_not_hold_the_sleepy_client() {
    let site = Site::new();
    let runtime = Runtime::new(2, 16).unwrap();
    runtime.block_on(async {
        let listener = SocketBuilder::new().listen(([127, 0, 0, 1], 0).into());
        let listener = listener.unwrap();
        let address = listener.local_addr().unwrap();
        let ctl = Arc::new(Ctl {
            http: address,
            https: address,
            stop: CancellationToken::new(),
            draining: AtomicBool::new(false),
            connector: Connector::new(Arc::new(site.tls())),
            counts: Counts::default(),
        });
        let mut clients = Clients::new(&runtime, 8);
        clients.start("sleepy (HTTP)".into(), |progress| {
            sleepy(ctl.clone(), progress)
        });
        let (stream, _) = listener.accept().await.unwrap();
        let options = ServerOptions::default();
        let socket = ritsu_ws::accept(stream, &options, Config::default()).await;
        let mut socket = socket.unwrap();
        let feed = async {
            for n in 0.. {
                let text = format!("msg {n} a {}", line("a", n));
                if socket.send(text.as_str()).await.is_err() {
                    break;
                }
                sleep(Duration::from_millis(100)).await;
            }
            // The client left. Before the stop that is a failure, afterwards the join decides.
            if ctl.stop.is_cancelled() {
                std::future::pending::<()>().await;
            }
        };
        let stop = async {
            // The first pause is over and the client reads.
            sleep(Duration::from_secs(2)).await;
            ctl.stop.cancel();
            clients.join(Duration::from_secs(10)).await
        };
        match either(stop, feed).await {
            Either::Left(joined) => drop(joined.unwrap()),
            Either::Right(()) => panic!("the client left before it was stopped"),
        }
    });
    runtime.shutdown();
}

#[test]
fn mixed_load_with_2_workers() {
    load("2");
}

#[test]
fn mixed_load_with_4_workers() {
    load("4");
}
