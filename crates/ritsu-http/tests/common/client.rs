//! Two requests of a client against connections with hostile bytes.
//!
//! The first byte of an input chooses the methods, the scheme, whether the requests use a
//! pool or one connection, whether the stream is interrupted, and whether flushes stay blocked.
//! The rest is what the servers send, one connection after the other.
//! Four bytes have a meaning of their own, so a response cannot contain them.
use super::within;
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_http::{
    proto::{
        response_framing, BodyDecoder, BodyEvent, Framing, Headers, Method, RequestHead,
        RequestParser, ResponseHead, ResponseParser,
    },
    Client, ClientConfig, ClientConnection, Connect, ConnectionConfig, Error, Origin, Scheme, Url,
};
use std::{
    collections::VecDeque,
    future::pending,
    io,
    sync::{Arc, Mutex},
};

/// The connection fails here.
pub const RESET: u8 = 0xfc;
/// One read ends here.
pub const SPLIT: u8 = 0xfd;
/// The bytes of the next connection follow.
pub const NEXT: u8 = 0xfe;
/// The rest comes only after another request on this connection. If the client waits for it
/// without a request, the connection ends.
pub const REQUEST: u8 = 0xff;

const HOPS: usize = 3;
const MAX_INTERIM: usize = 16;
const SECRETS: [&str; 3] = ["Authorization", "Cookie", "X-Token"];

enum Step {
    Data(VecDeque<u8>),
    Reset,
    Request,
}

/// One request and everything received between it and the next one on its connection.
pub struct Exchange {
    pub connection: usize,
    pub origin: Origin,
    pub request: RequestHead,
    /// Length of the request body.
    sent: usize,
    pub received: Vec<u8>,
    ended: bool,
}

struct Answer {
    head: ResponseHead,
    /// Absent if it is invalid or incomplete.
    body: Option<Vec<u8>>,
    reusable: bool,
}

impl Exchange {
    /// Read the response in one piece, from nothing but the bytes that followed this request.
    fn answer(&self) -> Option<Answer> {
        let limits = ConnectionConfig::default().limits;
        let mut rest = &self.received[..];
        let mut parser = ResponseParser::new(limits);
        let mut interim = 0;
        let head = loop {
            let (used, head) = parser.parse(rest).ok()?;
            rest = &rest[used..];
            let head = head?;
            if !head.status.is_informational() {
                break head;
            }
            interim += 1;
            if head.status.code() == 101 || interim > MAX_INTERIM {
                return None;
            }
        };
        let framing = response_framing(&self.request.method, &head).ok()?;
        let mut decoder = BodyDecoder::new(framing, limits);
        let mut body = Vec::new();
        let complete = loop {
            match decoder.decode(rest, usize::MAX) {
                Ok((used, BodyEvent::Data(data))) => {
                    body.extend_from_slice(data);
                    rest = &rest[used..];
                }
                Ok((used, BodyEvent::End)) => {
                    rest = &rest[used..];
                    break true;
                }
                Ok((_, BodyEvent::NeedInput)) => break self.ended && decoder.end_input(),
                Err(_) => break false,
            }
        };
        let open = head.wants_keep_alive() && framing != Framing::UntilClose;
        Some(Answer {
            reusable: complete && open && rest.is_empty(),
            body: complete.then_some(body),
            head,
        })
    }
}

#[derive(Default)]
struct World {
    /// What each further connection sends.
    ready: VecDeque<VecDeque<Step>>,
    opened: usize,
    refused: bool,
    reads: usize,
    /// No flush ends, although the server answers.
    blocked: bool,
    /// Reads fail this often before the next one looks for bytes, if at all.
    interrupts: Option<usize>,
    /// The same for writes and flushes.
    output_interrupts: Option<usize>,
    log: Vec<Exchange>,
}

#[derive(Clone, Default)]
struct Network(Arc<Mutex<World>>);
impl Connect for Network {
    type Stream = Stream;
    async fn connect(&self, origin: &Origin) -> io::Result<Stream> {
        let mut world = self.0.lock().unwrap();
        let steps = world.ready.pop_front();
        world.refused = steps.is_none();
        let steps = steps.ok_or(io::ErrorKind::ConnectionRefused)?;
        world.opened += 1;
        Ok(Stream {
            steps,
            number: world.opened,
            origin: origin.clone(),
            world: self.0.clone(),
        })
    }
}

struct Stream {
    steps: VecDeque<Step>,
    number: usize,
    origin: Origin,
    world: Arc<Mutex<World>>,
}
impl World {
    fn interrupt_output(&mut self) -> io::Result<()> {
        match &mut self.output_interrupts {
            Some(left @ 1..) => {
                *left -= 1;
                return Err(io::ErrorKind::Interrupted.into());
            }
            Some(left) => *left = [1, 2, 0, 100, 3][self.reads % 5],
            None => (),
        }
        Ok(())
    }
}
impl AsyncRead for Stream {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        // An interruption says nothing about the input, however many come in a row.
        if let Some(left @ 1..) = &mut self.world.lock().unwrap().interrupts {
            *left -= 1;
            return Err(io::ErrorKind::Interrupted.into());
        }
        // A client looks for an early answer while its first write is interrupted. No
        // server answers before a request.
        let asked = |world: &World| world.log.iter().any(|e| e.connection == self.number);
        if !asked(&self.world.lock().unwrap()) {
            pending::<()>().await;
        }
        if let Some(Step::Request) = self.steps.front() {
            let (idle, blocked) = {
                let world = self.world.lock().unwrap();
                let mut log = world.log.iter().rev();
                let last = log.find(|exchange| exchange.connection == self.number);
                let answer = last.and_then(Exchange::answer);
                let idle = answer.is_some_and(|answer| answer.reusable);
                (idle, world.blocked)
            };
            // An idle connection is silent however long a look at it takes, and only a
            // request ends that. Bytes that did arrive are earlier steps.
            if idle {
                pending::<()>().await;
            }
            // A client that waits for more meets the end, at once behind a blocked flush,
            // where it drops each read after one poll.
            if !blocked {
                ritsu::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            self.steps.clear();
        }
        let mut world = self.world.lock().unwrap();
        world.reads += 1;
        let reads = world.reads;
        // More than a task may repeat in one turn, among others.
        world.interrupts = world.interrupts.map(|_| [1, 2, 0, 100, 3][reads % 5]);
        let mut log = world.log.iter_mut().rev();
        let exchange = log.find(|exchange| exchange.connection == self.number);
        let exchange = exchange.expect("read before a request");
        let count = match self.steps.front_mut() {
            Some(Step::Data(data)) => {
                let count = data.len().min(dst.len());
                for (slot, byte) in dst.iter_mut().zip(data.drain(..count)) {
                    *slot = byte;
                    exchange.received.push(byte);
                }
                if data.is_empty() {
                    self.steps.pop_front();
                }
                count
            }
            Some(_) => return Err(io::ErrorKind::ConnectionReset.into()),
            None => 0,
        };
        exchange.ended |= count == 0;
        Ok(count)
    }
}
impl AsyncWrite for Stream {
    /// Takes one whole request. They are small, so the client passes them in one piece.
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.world.lock().unwrap().interrupt_output()?;
        let limits = ConnectionConfig::default().limits;
        let (used, request) = RequestParser::new(limits).parse(src).unwrap();
        let request = request.expect("a request in one piece");
        assert_eq!(
            request.headers.get_only("host"),
            Some(&*self.origin.authority()),
            "a request on a connection to another origin"
        );
        let mut world = self.world.lock().unwrap();
        let mut log = world.log.iter().rev();
        if let Some(last) = log.find(|exchange| exchange.connection == self.number) {
            assert!(
                last.answer().is_some_and(|answer| answer.reusable),
                "a request after a response that did not end cleanly"
            );
            assert!(!world.blocked, "a request behind a blocked flush");
            assert!(
                matches!(self.steps.front(), Some(Step::Request)),
                "bytes from before a request would become its response"
            );
        }
        if let Some(Step::Request) = self.steps.front() {
            self.steps.pop_front();
        }
        world.log.push(Exchange {
            connection: self.number,
            origin: self.origin.clone(),
            request,
            sent: src.len() - used,
            received: Vec::new(),
            ended: false,
        });
        Ok(src.len())
    }
    async fn flush(&mut self) -> io::Result<()> {
        if self.world.lock().unwrap().blocked {
            pending::<()>().await;
        }
        self.world.lock().unwrap().interrupt_output()
    }
}

fn headers(method: &Method) -> Headers {
    let mut headers = Headers::from_pairs([("Accept", "text/plain")]).unwrap();
    for name in SECRETS {
        headers.append(name, "secret").unwrap();
    }
    if *method == Method::Post {
        headers.append("Content-Type", "text/plain").unwrap();
    }
    headers
}

fn body(method: &Method) -> &'static [u8] {
    match method {
        Method::Post => b"body",
        _ => b"",
    }
}

/// The head and body of a response. The URL is known only to a pool.
type Response = (ResponseHead, Option<Url>, Result<Vec<u8>, Error>);

/// Compare the outcome of one call with the exchanges that it caused.
fn check(world: &World, before: usize, start: &Origin, result: Result<Response, Error>) {
    let exchanges = &world.log[before..];
    for exchange in exchanges.iter().filter(|e| e.origin != *start) {
        for name in SECRETS {
            let headers = &exchange.request.headers;
            assert!(!headers.contains(name), "{name} left its origin");
        }
        assert_eq!(exchange.sent, 0, "a body left its origin");
    }
    let mut hops = 0;
    for pair in exchanges.windows(2) {
        let (one, two) = (&pair[0], &pair[1]);
        if let Some(answer) = one.answer() {
            let code = answer.head.status.code();
            assert!(matches!(code, 301 | 302 | 303 | 307 | 308), "{code}");
            hops += 1;
            let secure = |e: &Exchange| e.origin.scheme() == Scheme::Https;
            assert!(!secure(one) || secure(two), "a redirect gave up https");
            continue;
        }
        let reused = |e: &Exchange| {
            let mut all = world.log.iter();
            !std::ptr::eq(all.find(|o| o.connection == e.connection).unwrap(), e)
        };
        assert!(
            one.received.is_empty() && reused(one) && !reused(two),
            "a repeated request that may have been answered"
        );
        assert!(one.request.method.is_idempotent());
        assert!(one.request == two.request && one.origin == two.origin);
    }
    assert!(hops <= HOPS, "{hops} redirects");

    let last = exchanges.last();
    let expected = last.and_then(Exchange::answer);
    match result {
        Ok((head, url, body)) => {
            let (last, expected) = (last.unwrap(), expected.expect("a response from nowhere"));
            assert_eq!(head, expected.head);
            assert_eq!(body.ok(), expected.body);
            if let Some(url) = url {
                assert_eq!(url.origin(), &last.origin);
                assert_eq!(url.target(), last.request.target);
            }
        }
        // A redirect can lead to an origin that refuses the connection.
        Err(error) => assert!(expected.is_none() || world.refused, "lost to {error}"),
    }
}

/// Run one input and return what happened, for tests that need to know.
pub fn raw(data: &[u8]) -> Vec<Exchange> {
    let Some((&choice, data)) = data.split_first() else {
        return Vec::new();
    };
    let method = |bits| match bits & 3 {
        0 => Method::Get,
        1 => Method::Head,
        2 => Method::Post,
        _ => Method::Delete,
    };
    let methods = [method(choice), method(choice >> 2)];
    let scheme = if choice & 16 == 0 { "http" } else { "https" };
    let pooled = choice & 32 == 0;

    let script = |bytes: &[u8]| {
        let mut steps = VecDeque::new();
        for part in bytes.split_inclusive(|byte| matches!(*byte, RESET | SPLIT | REQUEST)) {
            let (text, end) = match part.split_last() {
                Some((&RESET, text)) => (text, Some(Step::Reset)),
                Some((&REQUEST, text)) => (text, Some(Step::Request)),
                Some((&SPLIT, text)) => (text, None),
                _ => (part, None),
            };
            if !text.is_empty() {
                steps.push_back(Step::Data(text.iter().copied().collect()));
            }
            steps.extend(end);
        }
        steps
    };
    let network = Network::default();
    let world = &network.0;
    world.lock().unwrap().blocked = choice & 128 != 0;
    world.lock().unwrap().interrupts = (choice & 64 == 0).then_some(0);
    world.lock().unwrap().output_interrupts = (choice & 64 == 0).then_some(1);
    world.lock().unwrap().ready = data.split(|byte| *byte == NEXT).map(script).collect();

    within(async {
        let mut config = ClientConfig::default();
        config.max_redirects = HOPS;
        let limit = data.len();
        let start = Url::parse(&format!("{scheme}://a/")).unwrap();
        let start = start.origin();
        let client = Client::new(network.clone(), config);
        let mut connection = None;
        if !pooled {
            let stream = network.connect(start).await.unwrap();
            connection = Some(ClientConnection::new(stream, ConnectionConfig::default()));
        }
        for (method, target) in methods.into_iter().zip(["/1", "/2"]) {
            let before = world.lock().unwrap().log.len();
            let (mut headers, body) = (headers(&method), body(&method));
            let result = match &mut connection {
                Some(connection) => {
                    headers.append("Host", start.authority()).unwrap();
                    match connection.send(&method, target, &headers, body).await {
                        Ok(head) => Ok((head, None, connection.read_to_end(limit).await)),
                        Err(error) => Err(error),
                    }
                }
                None => {
                    let url = format!("{scheme}://a{target}");
                    match client.request(method, &url, headers, body).await {
                        Ok(mut response) => {
                            let body = response.read_to_end(limit).await;
                            let url = response.url().clone();
                            Ok((response.head().clone(), Some(url), body))
                        }
                        Err(error) => Err(error),
                    }
                }
            };
            check(&world.lock().unwrap(), before, start, result);
        }
        assert_eq!(client.open_connections(), client.idle_connections());
    });
    let mut world = world.lock().unwrap();
    // Each read takes a byte or meets an end, and nothing asks again and again.
    let most = data.len() + 4 * (world.log.len() + 1);
    assert!(world.reads <= most, "{} reads", world.reads);
    std::mem::take(&mut world.log)
}
