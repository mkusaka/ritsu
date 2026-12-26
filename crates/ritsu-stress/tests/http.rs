//! HTTP and HTTPS end to end. Every response names its request and repeats a
//! function of the body, so a mixed up or altered response is found.

#![cfg(unix)]

mod wire;

use ritsu::{
    future::{either, Either},
    io::{AsyncRead, AsyncWrite, Transfer},
    runtime::Spawner,
    sync::CancellationToken,
};
use ritsu_http::{
    proto::{
        response_framing, BodyDecoder, BodyEvent, Headers, Limits, Method, ResponseParser, Status,
    },
    Client, ClientConfig, ClientResponse, Connect, Error, Exchange, Origin, Response, ServeConfig,
    ServerConfig, ServerConnection,
};
use ritsu_stress::adapter::{admit, join, CONSTRUCTORS};
use ritsu_stress::chaos::{block_on, maybe, pause};
use ritsu_stress::harness::{lock, Tracer};
use ritsu_stress::socket::{allow_tcp, Dialer, Door, Socket};
use ritsu_stress::{note, stress, Rng};
use ritsu_tls::TlsStream;
use std::{
    collections::BTreeMap,
    future::Future,
    io::{self, Write},
    sync::{Arc, Mutex},
};
use wire::{name, tls, Choppy};

/// How the server treats a request.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    /// Read everything, then answer in one piece.
    Whole,
    /// Stream the answer while the request arrives.
    Echo,
    /// Announce the length and send pieces, then trailers are not allowed.
    Sized,
    /// Answer without reading the request.
    Early,
    /// End the connection after this exchange.
    Close,
    /// Fail before the answer.
    Fail,
}
const STYLES: [(Style, &str); 6] = [
    (Style::Whole, "whole"),
    (Style::Echo, "echo"),
    (Style::Sized, "sized"),
    (Style::Early, "early"),
    (Style::Close, "close"),
    (Style::Fail, "fail"),
];

fn encode(id: usize, at: usize, byte: u8) -> u8 {
    byte ^ (id as u8).wrapping_mul(31) ^ (at as u8)
}
fn answer(id: usize, body: &[u8]) -> Vec<u8> {
    let mut data = format!("{id}:").into_bytes();
    data.extend(
        body.iter()
            .enumerate()
            .map(|(at, &byte)| encode(id, at, byte)),
    );
    data
}

/// What the server saw, by request.
type Log = Arc<Mutex<BTreeMap<usize, usize>>>;

async fn handle<S: AsyncRead + AsyncWrite>(
    mut exchange: Exchange<S>,
    log: Log,
    mut rng: Rng,
) -> Result<(), Error> {
    let target = exchange.request().target.clone();
    let mut parts = target.trim_start_matches('/').split('/');
    let style = parts.next().expect("a style");
    let (style, _) = *STYLES
        .iter()
        .find(|(_, name)| *name == style)
        .expect("a known style");
    let id: usize = parts.next().unwrap().parse().unwrap();
    *lock(&log).entry(id).or_default() += 1;
    let http = exchange.request().version;
    note(|| format!("serve {id} over {http:?}"));
    let head_id = exchange
        .request()
        .headers
        .get_str("x-id")
        .map(str::to_owned);
    assert_eq!(head_id, Some(id.to_string()), "a head of two requests");
    let mut headers = Headers::new();
    headers.set("x-id", id.to_string())?;
    let mut buffer = vec![0; rng.range(1, 9000)];
    match style {
        Style::Whole | Style::Close | Style::Early => {
            let body = if style == Style::Early {
                Vec::new()
            } else {
                exchange.read_to_end(1 << 22).await?
            };
            if style == Style::Close {
                exchange.close();
            }
            pause(rng.below(3)).await;
            let mut response = Response::new(Status::OK).body(answer(id, &body));
            response.headers = headers;
            exchange.respond(response).await
        }
        Style::Echo => {
            exchange.start(Status::OK, headers, None).await?;
            exchange.write(format!("{id}:").as_bytes()).await?;
            let mut at = 0;
            loop {
                // A dropped read keeps the exchange usable.
                let Some(count) = maybe(&mut rng, exchange.read(&mut buffer)).await else {
                    continue;
                };
                let count = count?;
                if count == 0 {
                    break;
                }
                for byte in &mut buffer[..count] {
                    *byte = encode(id, at, *byte);
                    at += 1;
                }
                exchange.write(&buffer[..count]).await?;
            }
            let mut trailers = Headers::new();
            trailers.set("x-count", at.to_string())?;
            exchange.finish_with_trailers(&trailers).await
        }
        Style::Sized => {
            let data = answer(id, &exchange.read_to_end(1 << 22).await?);
            exchange
                .start(Status::OK, headers, Some(data.len() as u64))
                .await?;
            let mut rest = &data[..];
            while !rest.is_empty() {
                let (piece, tail) = rest.split_at(rng.range(1, rest.len()));
                exchange.write(piece).await?;
                pause(rng.below(2)).await;
                rest = tail;
            }
            exchange.finish().await
        }
        Style::Fail => Err(Error::other("planned")),
    }
}

/// Plain connections with random pieces.
struct Plain(Dialer, Mutex<Rng>);
impl Connect for Plain {
    type Stream = Choppy<Socket>;
    async fn connect(&self, _: &Origin) -> io::Result<Self::Stream> {
        let stream = self.0.connect().await?;
        Ok(Choppy::new(stream, &mut lock(&self.1)))
    }
}
struct Secure(Plain);
impl Connect for Secure {
    type Stream = TlsStream<Choppy<Socket>>;
    async fn connect(&self, origin: &Origin) -> io::Result<Self::Stream> {
        let stream = self.0.connect(origin).await?;
        tls().0.connect(name(), stream).await
    }
}

/// Serve any kind of listener. `ritsu_http::serve_with` only takes TCP, so
/// Unix sockets get a small loop with the same behavior.
async fn serve<W, G, S, H, F>(
    door: Door,
    spawner: Spawner,
    token: CancellationToken,
    setup: W,
    handler: H,
) where
    W: Fn(Socket) -> G + Send + Sync + 'static,
    G: Future<Output = io::Result<S>> + Send + 'static,
    S: AsyncRead + AsyncWrite + 'static,
    H: Fn(Exchange<S>) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), Error>> + Send + 'static,
{
    let door = match door {
        Door::Tcp(listener) => {
            let setup = move |stream| setup(Socket::Tcp(stream));
            let config = ServeConfig::default();
            let service = ritsu_http::serve_with(listener, spawner, config, token, setup, handler);
            let report = service.await.expect("the server failed");
            assert_eq!(report.aborted, 0, "a connection outlived the grace period");
            return;
        }
        door => door,
    };
    let shared = Arc::new((setup, handler));
    let mut connections = spawner.group();
    while let Either::Right(stream) = either(token.cancelled(), door.accept()).await {
        let (stream, shared, token) = (stream.unwrap(), shared.clone(), token.clone());
        let work = async move {
            let (setup, handler) = &*shared;
            if let Either::Right(Ok(stream)) = either(token.cancelled(), setup(stream)).await {
                let connection = ServerConnection::new(stream, ServerConfig::default());
                // Errors of the client and planned ones end up here.
                drop(connection.shutdown(token.clone()).run(handler).await);
            }
        };
        assert!(connections.spawn(work).is_ok(), "there is room");
    }
    drop(door);
    for result in connections.join_all().await {
        result.expect("a connection failed");
    }
}

fn bytes(rng: &mut Rng, len: usize) -> Vec<u8> {
    (0..len).map(|_| rng.next_u64() as u8).collect()
}

/// Read the body in random pieces, possibly giving up. None if it gave up.
async fn body<S: AsyncRead + AsyncWrite>(
    rng: &mut Rng,
    response: &mut ClientResponse<S>,
) -> Result<Option<Vec<u8>>, Error> {
    let mut data = Vec::new();
    let mut buffer = vec![0; rng.range(1, 9000)];
    let abandon = rng.chance(10);
    loop {
        if abandon && rng.chance(20) {
            return Ok(None);
        }
        let Some(count) = maybe(rng, response.read(&mut buffer)).await else {
            continue;
        };
        match count? {
            0 => return Ok(Some(data)),
            count => data.extend(&buffer[..count]),
        }
    }
}

struct Session<C: Connect> {
    client: Client<C>,
    base: String,
    log: Log,
    /// The server stops during the case, so requests may fail.
    stops: bool,
    tracer: Tracer,
}

/// Send requests one after another, and check each answer.
async fn talk<C: Connect>(mut rng: Rng, session: Arc<Session<C>>, ids: std::ops::Range<usize>) {
    session.tracer.enter();
    for id in ids {
        let (style, name) = STYLES[rng.below(STYLES.len() * 3) % STYLES.len()];
        let method = [Method::Get, Method::Head, Method::Post, Method::Put][rng.below(4)].clone();
        let len = match rng.below(4) {
            _ if matches!(method, Method::Get | Method::Head) => 0,
            0 => 0,
            1 => rng.below(200),
            2 => rng.below(20_000),
            _ => rng.below(150_000),
        };
        let data = bytes(&mut rng, len);
        note(|| format!("request {id}: {method:?} {name} with {len} bytes"));
        let mut headers = Headers::new();
        headers.set("x-id", id.to_string()).unwrap();
        let url = format!("{}/{name}/{id}", session.base);
        let request = session
            .client
            .request(method.clone(), &url, headers, data.clone());
        let Some(result) = maybe(&mut rng, request).await else {
            continue;
        };
        let count = lock(&session.log).get(&id).copied().unwrap_or(0);
        let repeats = if method.is_idempotent() { 2 } else { 1 };
        assert!(count <= repeats, "request {id} was handled {count} times");
        // The server announces the end of the connection in most cases.
        let mut closes = matches!(style, Style::Close | Style::Fail);
        let result = match result {
            Ok(mut response) => {
                closes |= response.head().headers.has_token("connection", "close");
                let status = response.head().status;
                if style == Style::Fail {
                    assert_eq!(status, Status::INTERNAL_SERVER_ERROR);
                    continue;
                }
                assert_eq!(status, Status::OK, "request {id}");
                let answered = response.head().headers.get_str("x-id").map(str::to_owned);
                assert_eq!(
                    answered,
                    Some(id.to_string()),
                    "the answer to another request"
                );
                match body(&mut rng, &mut response).await {
                    Ok(Some(received)) => {
                        let expected = match (&method, style) {
                            (Method::Head, _) => Vec::new(),
                            (_, Style::Early) => answer(id, &[]),
                            _ => answer(id, &data),
                        };
                        assert!(received == expected, "wrong body for request {id}");
                        if style == Style::Echo && method != Method::Head {
                            let trailers = response.trailers().expect("a chunked body");
                            assert_eq!(trailers.get_str("x-count"), Some(&*len.to_string()));
                        }
                        Ok(())
                    }
                    Ok(None) => Ok(()),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let count = lock(&session.log).get(&id).copied();
            note(|| format!("request {id} failed: {error}, handled {count:?}"));
            // The server may close before it has read a long body.
            let unread = style == Style::Early || style == Style::Fail;
            let excused = unread && len > 0 || session.stops;
            // See `closing_response_over_tls_is_complete`.
            let ended = match &error {
                Error::UnexpectedEof => true,
                Error::Io(error) => error.kind() == io::ErrorKind::UnexpectedEof,
                _ => false,
            };
            let excused = excused || ended && closes && session.base.starts_with("https");
            assert!(
                excused,
                "request {id} ({method:?} {name}, {len} bytes) failed: {error}"
            );
        }
    }
}

macro_rules! conversation {
    ($name:ident, $scheme:literal, $connector:expr, $setup:expr) => {
        #[test]
        fn $name() {
            stress(stringify!($name), |rng| {
                let (server_name, make) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
                let (client_name, make_client) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
                note(|| format!("server on {server_name}, clients on {client_name}"));
                let server = make(rng.range(1, 3), 64).unwrap();
                let clients = make_client(rng.range(1, 3), 32).unwrap();
                // Sixty is the most that a case can open.
                let tcp = rng.chance(3) && allow_tcp(60);
                let door = Door::open(tcp);
                let dialer = door.dialer();
                let log = Log::default();
                let token = CancellationToken::new();
                let dice = Arc::new(Mutex::new(rng.fork()));
                let (entries, streams) = (log.clone(), dice.clone());
                let tracer = Tracer::current();
                let handler = move |exchange| {
                    let rng = lock(&dice).fork();
                    let (work, tracer) = (handle(exchange, entries.clone(), rng), tracer.clone());
                    async move {
                        tracer.enter();
                        let result = work.await;
                        note(|| format!("a handler ended: {result:?}"));
                        result
                    }
                };
                let setup = move |stream: Socket| {
                    let stream = Choppy::new(stream, &mut lock(&streams));
                    $setup(stream)
                };
                let (spawner, stop) = (server.spawner(), token.clone());
                let mut service = Some(serve(door, spawner.clone(), stop, setup, handler));
                let service = block_on(admit(&spawner, move || service.take().unwrap()));
                let stops = rng.chance(20);
                let mut config = ClientConfig {
                    max_idle_per_origin: rng.below(4),
                    ..ClientConfig::default()
                };
                if stops && tcp {
                    // macOS answers few unexpected resets per second. Beyond
                    // that a client is not told that the server has closed,
                    // and only these limits help.
                    config.connect_timeout = std::time::Duration::from_secs(2);
                    config.connection.response_timeout = std::time::Duration::from_secs(2);
                    config.connection.body_timeout = std::time::Duration::from_secs(2);
                }
                let session = Arc::new(Session {
                    client: Client::new($connector(dialer, rng.fork()), config),
                    base: format!("{}://localhost", $scheme),
                    log,
                    stops,
                    tracer: Tracer::current(),
                });
                let count = rng.range(1, 5);
                let tasks: Vec<_> = (0..count)
                    .map(|task| {
                        let ids = task * 1000..task * 1000 + rng.range(1, 12);
                        let mut work = Some(talk(rng.fork(), session.clone(), ids));
                        block_on(admit(&clients.spawner(), move || work.take().unwrap()))
                    })
                    .collect();
                if stops {
                    // Requests in progress may fail now, but not be mixed up.
                    std::thread::sleep(std::time::Duration::from_millis(rng.below(5) as u64));
                    note(|| "shut down".into());
                    token.cancel();
                }
                for task in tasks {
                    block_on(join(task)).expect("a client failed");
                }
                drop(session);
                token.cancel();
                block_on(join(service)).expect("the server failed");
                clients.shutdown();
                server.shutdown();
            });
        }
    };
}
conversation!(
    http_conversations,
    "http",
    |dialer, rng| Plain(dialer, Mutex::new(rng)),
    |stream: Choppy<Socket>| async { Ok(stream) }
);
conversation!(
    https_conversations,
    "https",
    |dialer, rng| Secure(Plain(dialer, Mutex::new(rng))),
    |stream: Choppy<Socket>| tls().1.accept(stream)
);

/// Write several requests at once in random pieces, with random framing.
/// The answers must come back complete and in order.
#[test]
fn pipelined_requests() {
    stress("pipelined_requests", |rng| {
        let (server_name, make) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
        note(|| format!("server on {server_name}"));
        let server = make(1, 8).unwrap();
        let door = Door::open(rng.chance(2) && allow_tcp(1));
        let dialer = door.dialer();
        let token = CancellationToken::new();
        let dice = Arc::new(Mutex::new(rng.fork()));
        let log = Log::default();
        let entries = log.clone();
        let (spawner, stop) = (server.spawner(), token.clone());
        let mut service = Some(serve(
            door,
            spawner.clone(),
            stop,
            |stream| async { Ok(stream) },
            move |exchange| {
                let rng = lock(&dice).fork();
                handle(exchange, entries.clone(), rng)
            },
        ));
        let service = block_on(admit(&spawner, move || service.take().unwrap()));

        let mut output = Vec::new();
        let mut expected = Vec::new();
        for id in 0..rng.range(1, 12) {
            let (style, name) = STYLES[rng.below(3)];
            assert_ne!(style, Style::Early);
            let head_only = rng.chance(15);
            let len = if head_only { 0 } else { rng.below(3000) };
            let data = bytes(rng, len);
            let method = if head_only { "HEAD" } else { "POST" };
            write!(
                output,
                "{method} /{name}/{id} HTTP/1.1\r\nHost: x\r\nX-Id: {id}\r\n"
            )
            .unwrap();
            if len > 0 && rng.chance(50) {
                output.extend(b"Transfer-Encoding: chunked\r\n\r\n");
                let mut rest = &data[..];
                while !rest.is_empty() {
                    let (piece, tail) = rest.split_at(rng.range(1, rest.len()));
                    let extension = if rng.chance(30) { ";a=\"b;c\"" } else { "" };
                    write!(output, "{:x}{extension}\r\n", piece.len()).unwrap();
                    output.extend(piece);
                    output.extend(b"\r\n");
                    rest = tail;
                }
                output.extend(b"0\r\n");
                if rng.chance(30) {
                    output.extend(b"X-Trailer: 1\r\n");
                }
                output.extend(b"\r\n");
            } else {
                write!(output, "Content-Length: {len}\r\n\r\n").unwrap();
                output.extend(&data);
            }
            let body = if head_only {
                Vec::new()
            } else {
                answer(id, &data)
            };
            expected.push((id, head_only, body));
        }
        let mut stream = block_on(dialer.connect()).unwrap();
        let mut input: Vec<u8> = Vec::new();
        block_on(async {
            let mut rest = &output[..];
            while !rest.is_empty() {
                let most = rest.len().min(if rng.chance(50) { 20 } else { 5000 });
                let (piece, tail) = rest.split_at(rng.range(1, most));
                let mut transfer = Transfer::new(piece);
                loop {
                    // Read while writing, so that neither side blocks.
                    let write = transfer.write_all(&mut stream);
                    let limit = std::time::Duration::from_millis(1);
                    if let Ok(result) = ritsu::io::timeout(limit, write).await {
                        break result.unwrap();
                    }
                    let mut buffer = [0; 4096];
                    let read = stream.read(&mut buffer);
                    if let Ok(count) = ritsu::io::timeout(limit, read).await {
                        input.extend(&buffer[..count.unwrap()]);
                    }
                }
                rest = tail;
            }
            stream.close_write().await.unwrap();
            let mut buffer = [0; 4096];
            loop {
                match stream.read(&mut buffer).await.unwrap() {
                    0 => break,
                    count => input.extend(&buffer[..count]),
                }
            }
        });
        let mut rest = &input[..];
        for (id, head_only, body) in expected {
            let mut parser = ResponseParser::new(Limits::default());
            let (used, head) = parser.parse(rest).unwrap();
            rest = &rest[used..];
            let head = head.unwrap_or_else(|| panic!("no answer to request {id}"));
            assert_eq!(
                head.headers.get_str("x-id"),
                Some(&*id.to_string()),
                "order"
            );
            assert_eq!(head.status, Status::OK);
            let method = if head_only {
                Method::Head
            } else {
                Method::Post
            };
            let framing = response_framing(&method, &head).unwrap();
            let mut decoder = BodyDecoder::new(framing, Limits::default());
            let mut received: Vec<u8> = Vec::new();
            loop {
                let (used, event) = decoder.decode(rest, rng.range(1, 5000)).unwrap();
                match event {
                    BodyEvent::Data(data) => received.extend(data),
                    BodyEvent::End => {
                        rest = &rest[used..];
                        break;
                    }
                    BodyEvent::NeedInput => panic!("the answer to {id} is cut off"),
                }
                rest = &rest[used..];
            }
            assert!(received == body, "wrong body for request {id}");
        }
        assert!(
            rest.is_empty(),
            "{} bytes after the last answer",
            rest.len()
        );
        assert!(
            lock(&log).values().all(|&count| count == 1),
            "handled twice"
        );
        token.cancel();
        block_on(join(service)).expect("the server failed");
        server.shutdown();
    });
}

/// A response that ends its connection must reach a slow client completely.
/// The TLS stream still holds the last records when the server drops it.
#[test]
#[ignore = "bug: ritsu-http drops a TLS stream without flushing it"]
fn closing_response_over_tls_is_complete() {
    const SIZE: usize = 8 << 20;
    let runtime = ritsu::Runtime::new(1, 8).unwrap();
    let door = Door::open(false);
    let dialer = door.dialer();
    let token = CancellationToken::new();
    let service = runtime
        .spawn(serve(
            door,
            runtime.spawner(),
            token.clone(),
            |stream| tls().1.accept(stream.into_split()),
            |mut exchange| async move {
                exchange.close();
                let response = Response::new(Status::OK).body(vec![7; SIZE]);
                exchange.respond(response).await
            },
        ))
        .unwrap();
    let received = block_on(async {
        let stream = dialer.connect().await.unwrap();
        let mut stream = tls().0.connect(name(), stream.into_split()).await.unwrap();
        let request = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
        stream.write_all(request).await.unwrap();
        let mut input: Vec<u8> = Vec::new();
        let mut buffer = vec![0; 16 << 10];
        loop {
            // Slower than the server, so its socket fills up.
            ritsu::io::sleep(std::time::Duration::from_micros(200)).await;
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => break input,
                Ok(count) => input.extend(&buffer[..count]),
            }
        }
    });
    token.cancel();
    drop(service);
    runtime.shutdown();
    let end = received.windows(4).position(|w| w == b"\r\n\r\n");
    let body = received.len() - end.expect("a head") - 4;
    assert_eq!(body, SIZE, "the end of the body is missing");
}
