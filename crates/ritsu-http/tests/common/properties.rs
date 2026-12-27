//! Properties of the HTTP parsers and encoders that hold for any input.
//! Shared by tests/properties.rs and the fuzz targets in /fuzz.
#![allow(dead_code)]
use ritsu_http::{proto::*, Url};

/// Small enough that random input reaches every limit.
pub const TIGHT: Limits = Limits {
    start_line: 48,
    header_line: 40,
    headers: 5,
    head_bytes: 160,
    trailer_bytes: 60,
    chunk_line: 24,
    chunk_extension_bytes: 32,
};

/// How to deliver an input.
#[derive(Debug, Clone)]
pub struct Delivery {
    pub limits: Limits,
    /// Sizes of the pieces, repeated until the input ends.
    pub cuts: Vec<u8>,
}

impl Delivery {
    /// Split raw input of a fuzzer. The low bits of the first byte count the
    /// sizes that follow it, and its highest bit selects the default limits.
    pub fn from_bytes(data: &[u8]) -> (Self, &[u8]) {
        let Some((&first, rest)) = data.split_first() else {
            return (Self::new(TIGHT, &[]), data);
        };
        let (cuts, input) = rest.split_at(usize::from(first & 7).min(rest.len()));
        let limits = if first & 0x80 == 0 {
            TIGHT
        } else {
            Limits::default()
        };
        (Self::new(limits, cuts), input)
    }

    pub fn new(limits: Limits, cuts: &[u8]) -> Self {
        Self {
            limits,
            cuts: cuts.to_vec(),
        }
    }

    /// Pieces of the input, which can be empty. Without a positive size, the
    /// input stays whole.
    pub fn pieces<'a>(&self, mut input: &'a [u8]) -> Vec<&'a [u8]> {
        if self.cuts.iter().all(|&cut| cut == 0) {
            return vec![input];
        }
        let mut pieces = Vec::new();
        for &cut in self.cuts.iter().cycle() {
            if input.is_empty() {
                break;
            }
            let (piece, rest) = input.split_at(input.len().min(cut.into()));
            pieces.push(piece);
            input = rest;
        }
        pieces
    }

    /// Largest piece of a body to ask for.
    fn most(&self) -> usize {
        1 + usize::from(self.cuts.first().copied().unwrap_or(0))
    }
}

/// Both message directions behind one interface.
pub trait Parser {
    type Head: std::fmt::Debug + Clone + PartialEq;
    fn new(limits: Limits) -> Self;
    fn parse(&mut self, input: &[u8]) -> Result<(usize, Option<Self::Head>), ParseError>;
    fn is_partial(&self) -> bool;
    fn headers(head: &Self::Head) -> &Headers;
    fn framing(head: &Self::Head) -> Result<Framing, ParseError>;
    /// Encode a head without the fields that the encoder manages itself.
    fn encode(head: &Self::Head, headers: &Headers, length: BodyLength) -> Option<Vec<u8>>;
    /// What an encoded head must preserve besides its fields.
    fn same_start(a: &Self::Head, b: &Self::Head) -> bool;
}

impl Parser for RequestParser {
    type Head = RequestHead;
    fn new(limits: Limits) -> Self {
        RequestParser::new(limits)
    }
    fn parse(&mut self, input: &[u8]) -> Result<(usize, Option<RequestHead>), ParseError> {
        RequestParser::parse(self, input)
    }
    fn is_partial(&self) -> bool {
        RequestParser::is_partial(self)
    }
    fn headers(head: &RequestHead) -> &Headers {
        &head.headers
    }
    fn framing(head: &RequestHead) -> Result<Framing, ParseError> {
        assert_ne!(head.framing, Framing::UntilClose);
        Ok(head.framing)
    }
    fn encode(head: &RequestHead, headers: &Headers, length: BodyLength) -> Option<Vec<u8>> {
        // These interpret values that a client controls.
        assert!(head.path().starts_with(['/', '*']) || head.method == Method::Connect);
        let _ = (head.query(), head.offers_upgrade("websocket"));
        let _ = headers.matches_etag("if-none-match", "\"a\"");

        let mut out = Vec::new();
        let result = encode_request(
            &mut out,
            &head.method,
            &head.target,
            headers,
            length,
            Some("close"),
        );
        // Only HTTP/1.0 requests may lack the field that the encoder requires.
        assert_eq!(result.is_ok(), headers.contains("host"));
        assert_eq!(result.is_ok(), !out.is_empty());
        assert!(result.is_ok() || head.version == Version::Http10);
        result.ok().map(|()| out)
    }
    fn same_start(a: &RequestHead, b: &RequestHead) -> bool {
        a.method == b.method && a.target == b.target
    }
}

impl Parser for ResponseParser {
    type Head = ResponseHead;
    fn new(limits: Limits) -> Self {
        ResponseParser::new(limits)
    }
    fn parse(&mut self, input: &[u8]) -> Result<(usize, Option<ResponseHead>), ParseError> {
        ResponseParser::parse(self, input)
    }
    fn is_partial(&self) -> bool {
        ResponseParser::is_partial(self)
    }
    fn headers(head: &ResponseHead) -> &Headers {
        &head.headers
    }
    fn framing(head: &ResponseHead) -> Result<Framing, ParseError> {
        assert_eq!(
            response_framing(&Method::Head, head),
            Ok(Framing::Length(0))
        );
        response_framing(&Method::Get, head)
    }
    fn encode(head: &ResponseHead, headers: &Headers, length: BodyLength) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        encode_response(&mut out, head.status, headers, length, None).unwrap();
        Some(out)
    }
    fn same_start(a: &ResponseHead, b: &ResponseHead) -> bool {
        a.status == b.status
    }
}

/// A received message. A body can end early with the input.
#[derive(Debug, Clone, PartialEq)]
pub struct Received<H> {
    pub head: H,
    pub framing: Framing,
    pub body: Vec<u8>,
    pub trailers: Option<Headers>,
    pub complete: bool,
}

/// Everything observable about one stream of messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome<H> {
    pub messages: Vec<Received<H>>,
    pub error: Option<ParseError>,
    /// The input ends inside a head.
    pub partial: bool,
}

fn within(headers: &Headers, limits: &Limits, total: usize) {
    assert!(headers.len() <= limits.headers);
    let mut size = 0;
    for (name, value) in headers.iter() {
        assert!(!name.is_empty());
        assert!(name.len() + value.len() < limits.header_line);
        size += name.len() + value.len() + 3;
    }
    assert!(size <= total);
}

/// Decode one body. Returns the unused pieces, starting with the rest of the
/// first one, or None once the input has ended.
fn read_body<'a>(
    decoder: &mut BodyDecoder,
    mut piece: &'a [u8],
    rest: &mut impl Iterator<Item = &'a [u8]>,
    limits: &Limits,
    most: usize,
    body: &mut Vec<u8>,
) -> Result<Option<&'a [u8]>, ParseError> {
    loop {
        let (used, event) = match decoder.decode(piece, most) {
            Ok(step) => step,
            Err(error) => {
                // The first error is permanent.
                assert_eq!(decoder.decode(b"0\r\n\r\n", most), Err(error));
                assert!(!decoder.is_done());
                return Err(error);
            }
        };
        piece = &piece[used..];
        match event {
            BodyEvent::Data(data) => {
                assert!((1..=most).contains(&data.len()) && data.len() <= used);
                body.extend_from_slice(data);
            }
            BodyEvent::NeedInput => {
                assert!(piece.is_empty() && !decoder.is_done());
                match rest.next() {
                    Some(next) => piece = next,
                    None => return Ok(None),
                }
            }
            BodyEvent::End => {
                assert!(decoder.is_done());
                assert_eq!(decoder.decode(piece, most), Ok((0, BodyEvent::End)));
                if let Some(trailers) = decoder.trailers() {
                    within(trailers, limits, limits.trailer_bytes);
                }
                return Ok(Some(piece));
            }
        }
    }
}

/// Read messages until the input ends or is rejected.
pub fn receive<'a, P: Parser>(
    pieces: impl IntoIterator<Item = &'a [u8]>,
    limits: Limits,
    most: usize,
) -> Outcome<P::Head> {
    let mut parser = P::new(limits);
    let mut out = Outcome {
        messages: Vec::new(),
        error: None,
        partial: false,
    };
    let mut pieces = pieces.into_iter();
    let mut size = 0;
    let mut piece = pieces.next().unwrap_or_default();
    loop {
        let (used, head) = match parser.parse(piece) {
            Ok(step) => step,
            Err(error) => {
                let again = parser.parse(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n");
                assert_eq!(again.unwrap_err(), error);
                out.error = Some(error);
                return out;
            }
        };
        size += used;
        assert!(size <= limits.head_bytes);
        piece = &piece[used..];
        let Some(head) = head else {
            assert!(piece.is_empty());
            match pieces.next() {
                Some(next) => piece = next,
                None => {
                    out.partial = parser.is_partial();
                    return out;
                }
            }
            continue;
        };
        assert!(!parser.is_partial());
        within(P::headers(&head), &limits, size);
        size = 0;
        let framing = match P::framing(&head) {
            Ok(framing) => framing,
            Err(error) => {
                out.error = Some(error);
                return out;
            }
        };
        let mut decoder = BodyDecoder::new(framing, limits);
        let mut body = Vec::new();
        let rest = read_body(&mut decoder, piece, &mut pieces, &limits, most, &mut body);
        let complete = match rest {
            Ok(None) => decoder.end_input(),
            Ok(Some(_)) => true,
            Err(_) => false,
        };
        match framing {
            Framing::Length(length) => {
                assert_eq!(complete, body.len() as u64 == length);
                let left = decoder.remaining().unwrap();
                assert_eq!(left + body.len() as u64, length);
            }
            Framing::UntilClose => assert!(complete),
            Framing::Chunked => (),
        }
        out.messages.push(Received {
            head,
            framing,
            body,
            trailers: decoder.trailers().cloned(),
            complete,
        });
        match rest {
            Ok(Some(unused)) => piece = unused,
            Ok(None) => return out,
            Err(error) => {
                out.error = Some(error);
                return out;
            }
        }
    }
}

/// Any split of the input gives the same messages, and each complete one
/// survives encoding and parsing.
pub fn messages<P: Parser>(input: &[u8], delivery: &Delivery) -> Outcome<P::Head> {
    let whole = receive::<P>([input], delivery.limits, usize::MAX);
    let split = receive::<P>(delivery.pieces(input), delivery.limits, delivery.most());
    assert_eq!(whole, split);
    for message in whole.messages.iter().filter(|message| message.complete) {
        round_trip::<P>(message, delivery);
    }
    whole
}

/// Fields that the encoder writes from its arguments.
const MANAGED: [&str; 8] = [
    "connection",
    "content-length",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

fn unmanaged(headers: &Headers) -> Headers {
    let mut headers = headers.clone();
    headers.retain(|name| !MANAGED.iter().any(|other| name.eq_ignore_ascii_case(other)));
    headers
}

fn round_trip<P: Parser>(message: &Received<P::Head>, delivery: &Delivery) {
    let headers = unmanaged(P::headers(&message.head));
    let length = match message.framing {
        Framing::Length(length) => BodyLength::Fixed(length),
        Framing::Chunked => BodyLength::Chunked,
        Framing::UntilClose => BodyLength::None,
    };
    let Some(mut wire) = P::encode(&message.head, &headers, length) else {
        return;
    };
    if message.framing == Framing::Chunked {
        for piece in delivery.pieces(&message.body) {
            encode_chunk(&mut wire, piece);
        }
        let trailers = message.trailers.as_ref().expect("a complete body");
        encode_last_chunk(&mut wire, trailers).unwrap();
    } else {
        wire.extend_from_slice(&message.body);
    }
    let end = wire.len();
    let follows = message.framing != Framing::UntilClose;
    if follows {
        // Bytes of the next message must not be touched.
        wire.extend_from_slice(b"X");
    }
    // Room for the fields that the encoder adds, and for the space that it writes
    // after the colon of a field that came without one.
    let trailers = message.trailers.as_ref().map_or(0, Headers::len);
    let limits = Limits {
        trailer_bytes: delivery.limits.trailer_bytes + trailers,
        head_bytes: delivery.limits.head_bytes + 100,
        header_line: delivery.limits.header_line + 40,
        headers: delivery.limits.headers + 3,
        ..delivery.limits
    };
    let again = receive::<P>(delivery.pieces(&wire), limits, delivery.most());
    assert_eq!((again.error, again.partial), (None, follows), "{end}");
    let [received] = &again.messages[..] else {
        panic!("one message became {:?}", again.messages);
    };
    assert!(P::same_start(&received.head, &message.head));
    assert_eq!(unmanaged(P::headers(&received.head)), headers);
    assert_eq!(received.framing, message.framing);
    assert!(received.body == message.body && received.complete);
    assert_eq!(received.trailers, message.trailers);
}

/// As [messages], for a body without a head.
pub fn body(input: &[u8], framing: Framing, delivery: &Delivery) {
    let run = |pieces: Vec<&[u8]>, most| {
        let mut decoder = BodyDecoder::new(framing, delivery.limits);
        let mut body = Vec::new();
        let mut pieces = pieces.into_iter();
        let first = pieces.next().unwrap_or_default();
        let limits = &delivery.limits;
        let rest = read_body(&mut decoder, first, &mut pieces, limits, most, &mut body);
        // Everything after the body, in one piece.
        let rest = rest.map(|rest| {
            rest.map(|rest| {
                let mut rest = rest.to_vec();
                pieces.for_each(|piece| rest.extend_from_slice(piece));
                rest
            })
        });
        (body, rest, decoder.trailers().cloned())
    };
    let whole = run(vec![input], usize::MAX);
    assert_eq!(whole, run(delivery.pieces(input), delivery.most()));
    assert!(whole.0.len() <= input.len());
}

/// An accepted URL is written in a form that means the same, and references
/// resolve to URLs with the same property.
pub fn url(text: &str, reference: &str) {
    let stable = |url: &Url| {
        assert_eq!(Url::parse(&url.to_string()).as_ref(), Ok(url));
        assert!(url.target().starts_with('/'));
        assert!(url.target().bytes().all(|b| b.is_ascii_graphic()));
        assert_ne!(url.origin().port(), 0);
        // Whatever a URL contains can be sent.
        let host = Headers::from_pairs([("Host", url.origin().authority())]).unwrap();
        let mut out = Vec::new();
        let none = BodyLength::None;
        encode_request(&mut out, &Method::Get, url.target(), &host, none, None).unwrap();
        let mut parser = RequestParser::new(Limits {
            start_line: usize::MAX,
            header_line: usize::MAX,
            head_bytes: usize::MAX,
            ..Limits::default()
        });
        let head = parser.parse(&out).unwrap().1.unwrap();
        assert_eq!(head.target, url.target());
    };
    if let Ok(base) = Url::parse(text) {
        stable(&base);
        if let Ok(joined) = base.join(reference) {
            stable(&joined);
        }
    }
}

/// A name and what to do with raw input.
type Target = (&'static str, fn(&[u8]));

/// The fuzz targets by name. Their stored inputs also run as ordinary tests.
pub const TARGETS: [Target; 4] = [
    ("http_request", raw::request),
    ("http_response", raw::response),
    ("http_body", raw::body),
    ("http_url", raw::url),
];

/// Turns the bytes of a fuzzer into arguments.
pub mod raw {
    use super::*;

    /// Pipelined requests with their bodies.
    pub fn request(data: &[u8]) {
        let (delivery, input) = Delivery::from_bytes(data);
        messages::<RequestParser>(input, &delivery);
    }

    /// Responses with their bodies.
    pub fn response(data: &[u8]) {
        let (delivery, input) = Delivery::from_bytes(data);
        messages::<ResponseParser>(input, &delivery);
    }

    /// One byte that selects the framing, then the body.
    pub fn body(data: &[u8]) {
        let (delivery, input) = Delivery::from_bytes(data);
        let Some((&kind, input)) = input.split_first() else {
            return;
        };
        let framing = match kind {
            0..=31 => Framing::Length(kind.into()),
            b'M' => Framing::Length(u64::MAX),
            b'E' => Framing::UntilClose,
            _ => Framing::Chunked,
        };
        super::body(input, framing, &delivery);
    }

    /// A URL, a newline and a reference.
    pub fn url(data: &[u8]) {
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        let (url, reference) = text.split_once('\n').unwrap_or((text, "../x?y"));
        super::url(url, reference);
    }
}
