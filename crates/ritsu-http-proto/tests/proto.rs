//! Framing tests that need no runtime.
use ritsu::time::{RandomSource, SplitMix64};
use ritsu_http_proto::*;
use std::time::{Duration, UNIX_EPOCH};

/// Everything observable about one parsed stream.
#[derive(Debug, Clone, PartialEq, Default)]
struct Outcome {
    messages: Vec<(RequestHead, Vec<u8>, Option<Headers>)>,
    error: Option<ParseError>,
    unfinished: bool,
}

/// Parse a stream of requests delivered in the given pieces.
fn requests<'a>(pieces: impl IntoIterator<Item = &'a [u8]>, limits: Limits) -> Outcome {
    let mut parser = RequestParser::new(limits);
    let mut current: Option<(RequestHead, BodyDecoder, Vec<u8>)> = None;
    let mut out = Outcome::default();
    for mut piece in pieces {
        loop {
            if let Some((_, decoder, body)) = &mut current {
                match decoder.decode(piece, 7) {
                    Err(e) => {
                        out.error = Some(e);
                        assert_eq!(decoder.decode(b"0\r\n\r\n", 7), Err(e));
                        return out;
                    }
                    Ok((used, event)) => {
                        piece = &piece[used..];
                        match event {
                            BodyEvent::Data(data) => {
                                assert!(!data.is_empty() && data.len() <= 7);
                                body.extend_from_slice(data);
                            }
                            BodyEvent::NeedInput => {
                                assert!(piece.is_empty());
                                break;
                            }
                            BodyEvent::End => {
                                let (head, decoder, body) = current.take().unwrap();
                                assert!(decoder.is_done());
                                out.messages.push((head, body, decoder.trailers().cloned()));
                            }
                        }
                    }
                }
                continue;
            }
            match parser.parse(piece) {
                Err(e) => {
                    out.error = Some(e);
                    assert_eq!(parser.parse(b"GET / HTTP/1.0\r\n\r\n"), Err(e));
                    return out;
                }
                Ok((used, head)) => {
                    piece = &piece[used..];
                    match head {
                        Some(head) => {
                            let decoder = BodyDecoder::new(head.framing, limits);
                            current = Some((head, decoder, Vec::new()));
                        }
                        None => {
                            assert!(piece.is_empty());
                            break;
                        }
                    }
                }
            }
        }
    }
    out.unfinished = current.is_some() || parser.is_partial();
    out
}

fn small() -> Limits {
    let mut limits = Limits::default();
    limits.start_line = 40;
    limits.header_line = 40;
    limits.headers = 4;
    limits.head_bytes = 120;
    limits.trailer_bytes = 40;
    limits.chunk_line = 24;
    limits.chunk_extension_bytes = 30;
    limits
}

fn post(rest: &str) -> Vec<u8> {
    format!("POST / HTTP/1.1\r\nHost: a\r\n{rest}").into_bytes()
}

fn valid() -> Vec<(Vec<u8>, usize)> {
    vec![
        (b"GET /a?b=c HTTP/1.1\r\nHost: a:80\r\n\r\n".to_vec(), 1),
        (b"\r\nGET / HTTP/1.0\r\n\r\n".to_vec(), 1),
        (b"OPTIONS * HTTP/1.1\r\nHost:\r\n\r\n".to_vec(), 1),
        (b"CONNECT a:1 HTTP/1.1\r\nHost: a:1\r\n\r\n".to_vec(), 1),
        (b"GET http://A/x HTTP/1.1\r\nhost: \t a \t\r\n\r\n".to_vec(), 1),
        (b"X-Y / HTTP/1.9\r\nHost: [::1]:8\r\n\r\n".to_vec(), 1),
        (
            post("Content-Length: 11\r\n\r\nhello worldGET / HTTP/1.0\r\n\r\n"),
            2,
        ),
        (post("Content-Length: 2, 2\r\n\r\nokX / HTTP/1.0\r\n\r\n"), 2),
        (
            post("Transfer-Encoding: Chunked\r\n\r\n00b;a=\"\\\"x\";b\r\nhello world\r\n1\r\n!\r\n0\r\nT: v\r\n\r\nGET / HTTP/1.0\r\n\r\n"),
            2,
        ),
        (post("Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n"), 1),
    ]
}

fn malformed() -> Vec<(Vec<u8>, ParseError)> {
    use ParseError::*;
    let get = |rest: &str| format!("GET / HTTP/1.1\r\n{rest}").into_bytes();
    let chunked = |rest: &str| post(&format!("Transfer-Encoding: chunked\r\n\r\n{rest}"));
    vec![
        // Content-Length validation precedes the coding and version checks.
        (
            post("Transfer-Encoding: chunked\r\nContent-Length: 3, 4\r\n\r\n"),
            ConflictingContentLength,
        ),
        (
            post("Content-Length: 0, +0\r\nTransfer-Encoding: gzip\r\n\r\n"),
            InvalidContentLength,
        ),
        (
            post("Transfer-Encoding:\r\nContent-Length: 00, 0\r\n\r\n"),
            AmbiguousLength,
        ),
        // Line endings.
        (b"GET / HTTP/1.1\nHost: a\r\n\r\n".to_vec(), BareLf),
        (b"GET / HTTP/1.1\rHost: a\r\n\r\n".to_vec(), BareCr),
        (get("Host: a\r\r\n\r\n"), BareCr),
        (get("Host: a\n\n"), BareLf),
        (
            get("Host: a\r\nX: b\rTransfer-Encoding: chunked\r\n\r\n"),
            BareCr,
        ),
        (
            b"\r\n\r\nGET / HTTP/1.1\r\n\r\n".to_vec(),
            InvalidRequestLine,
        ),
        // Request line.
        (b"GET  / HTTP/1.1\r\n".to_vec(), InvalidRequestLine),
        (b"GET / HTTP/1.1 \r\n".to_vec(), InvalidRequestLine),
        (b" GET / HTTP/1.1\r\n".to_vec(), InvalidRequestLine),
        (b"GET\t/ HTTP/1.1\r\n".to_vec(), InvalidRequestLine),
        (b"GET /\r\n".to_vec(), InvalidRequestLine),
        (b"G@T / HTTP/1.1\r\n".to_vec(), InvalidRequestLine),
        (b"GET / http/1.1\r\n".to_vec(), InvalidRequestLine),
        (b"GET / HTTP/1.10\r\n".to_vec(), InvalidRequestLine),
        (b"GET /\xff HTTP/1.1\r\n".to_vec(), InvalidRequestLine),
        (b"GET / HTTP/2.0\r\n".to_vec(), UnsupportedVersion),
        (b"GET /\0 HTTP/1.1\r\n".to_vec(), InvalidTarget),
        (b"GET /#x HTTP/1.1\r\n".to_vec(), InvalidTarget),
        (b"GET a HTTP/1.1\r\n".to_vec(), InvalidTarget),
        (b"GET * HTTP/1.1\r\n".to_vec(), InvalidTarget),
        (b"GET http://u@a/ HTTP/1.1\r\n".to_vec(), InvalidTarget),
        (b"CONNECT / HTTP/1.1\r\n".to_vec(), InvalidTarget),
        // Fields.
        (get("Host : a\r\n"), WhitespaceBeforeColon),
        (get("Host\t: a\r\n"), WhitespaceBeforeColon),
        (get(" Host: a\r\n"), ObsoleteFold),
        (get("Host: a\r\n\tb\r\n"), ObsoleteFold),
        (get("Host a\r\n"), InvalidHeaderName),
        (get(": a\r\n"), InvalidHeaderName),
        (get("H(st: a\r\n"), InvalidHeaderName),
        (get("Host: a\0\r\n"), InvalidHeaderValue),
        (get("Host: a\x7f\r\n"), InvalidHeaderValue),
        // Host.
        (get("\r\n"), InvalidHost),
        (get("Host: a\r\nHost: a\r\n\r\n"), InvalidHost),
        (get("Host: a, b\r\n\r\n"), InvalidHost),
        (get("Host: a/b\r\n\r\n"), InvalidHost),
        (get("Host: a:b\r\n\r\n"), InvalidHost),
        (get("Host: [::1\r\n\r\n"), InvalidHost),
        (
            b"GET http://a/ HTTP/1.1\r\nHost: b\r\n\r\n".to_vec(),
            InvalidHost,
        ),
        // Lengths.
        (
            post("Content-Length: 1\r\nContent-Length: 2\r\n\r\n"),
            ConflictingContentLength,
        ),
        (
            post("Content-Length: 1, 2\r\n\r\n"),
            ConflictingContentLength,
        ),
        (post("Content-Length: +1\r\n\r\n"), InvalidContentLength),
        (
            post(
                "Example: ok\r\nTRANSFER-ENCODING:\r\nExample: value\r\ncOnTeNt-LeNgTh: +1\r\n\r\n",
            ),
            InvalidContentLength,
        ),
        (post("Content-Length: -1\r\n\r\n"), InvalidContentLength),
        (post("Content-Length: 0x1\r\n\r\n"), InvalidContentLength),
        (post("Content-Length: 1 1\r\n\r\n"), InvalidContentLength),
        (post("Content-Length: 1,\r\n\r\n"), InvalidContentLength),
        (post("Content-Length:\r\n\r\n"), InvalidContentLength),
        (
            post("Content-Length: 18446744073709551616\r\n\r\n"),
            InvalidContentLength,
        ),
        (
            post("Content-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n"),
            AmbiguousLength,
        ),
        (
            post("Transfer-Encoding: x\r\nContent-Length: 5\r\n\r\n"),
            AmbiguousLength,
        ),
        (
            post("Transfer-Encoding: gzip, chunked\r\n\r\n"),
            UnsupportedTransferEncoding,
        ),
        (
            post("Transfer-Encoding: gzip, br\r\nTransfer-Encoding:\tChUnKeD\r\n\r\n"),
            UnsupportedTransferEncoding,
        ),
        (
            post("Transfer-Encoding: gzip,\r\nTransfer-Encoding: chunked\r\n\r\n"),
            InvalidTransferEncoding,
        ),
        (
            post("Transfer-Encoding: chunked, gzip\r\n\r\n"),
            InvalidTransferEncoding,
        ),
        (
            post("Transfer-Encoding: chunked, chunked\r\n\r\n"),
            InvalidTransferEncoding,
        ),
        (
            post("Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n"),
            InvalidTransferEncoding,
        ),
        (
            post("Transfer-Encoding: chunked;q=1\r\n\r\n"),
            InvalidTransferEncoding,
        ),
        (
            post("Transfer-Encoding: xchunked\r\n\r\n"),
            InvalidTransferEncoding,
        ),
        (
            post("Transfer-Encoding: \x0bchunked\r\n\r\n"),
            InvalidHeaderValue,
        ),
        (post("Transfer-Encoding:\r\n\r\n"), InvalidTransferEncoding),
        (
            b"POST / HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
            InvalidTransferEncoding,
        ),
        // Chunks.
        (chunked("\r\n"), InvalidChunkSize),
        (chunked("g\r\n"), InvalidChunkSize),
        (chunked("0x1\r\n"), InvalidChunkSize),
        (chunked("-1\r\n"), InvalidChunkSize),
        (chunked(" 1\r\n"), InvalidChunkSize),
        (chunked("1 \r\n"), InvalidChunkSize),
        (chunked("1 ;a\r\n"), InvalidChunkSize),
        (chunked("10000000000000000\r\n"), InvalidChunkSize),
        (chunked("1\nx"), BareLf),
        (chunked("1;a\nx"), BareLf),
        (chunked("1;a\rx"), BareCr),
        (chunked("1;\r\n"), InvalidChunkExtension),
        (chunked("1;a=\r\n"), InvalidChunkExtension),
        (chunked("1;a=\"b\r\n"), InvalidChunkExtension),
        (chunked("1;a=\"b\\\r\n"), InvalidChunkExtension),
        (chunked("1;a b\r\n"), InvalidChunkExtension),
        (chunked("1\r\nxy\r\n"), InvalidChunkEnd),
        (chunked("1\r\nx\n"), InvalidChunkEnd),
        (chunked("1\r\nx\r\r"), InvalidChunkEnd),
        (chunked("0\r\nContent-Length: 1\r\n\r\n"), ForbiddenTrailer),
        (chunked("0\r\nhost: x\r\n\r\n"), ForbiddenTrailer),
        (chunked("0\r\nA : x\r\n\r\n"), WhitespaceBeforeColon),
        (chunked("0\r\n x\r\n\r\n"), ObsoleteFold),
        (chunked("0\r\nA: x\nB: y\r\n\r\n"), BareLf),
        (chunked("0\r\nA: x\r\n\n"), BareLf),
        (chunked("1;a=\"b\rc\"\r\n"), BareCr),
        (chunked("1;a=\"b\nc\"\r\n"), BareLf),
    ]
}

#[test]
fn a_pending_cr_is_not_a_complete_leading_blank() {
    let mut request = RequestParser::new(Limits::default());
    assert_eq!(request.parse(b"\r").unwrap(), (1, None));
    assert!(request.is_partial());
    assert_eq!(request.parse(b"\n").unwrap(), (1, None));
    assert!(!request.is_partial());
    assert_eq!(request.parse(b"\r").unwrap(), (1, None));
    assert!(request.is_partial());

    let mut response = ResponseParser::new(Limits::default());
    assert_eq!(response.parse(b"\r").unwrap(), (1, None));
    assert!(response.is_partial());
}

#[test]
fn every_split_point_gives_the_same_result() {
    let corpus = valid()
        .into_iter()
        .map(|(input, count)| (input, count, None))
        .chain(malformed().into_iter().map(|(i, e)| (i, 0, Some(e))));
    for (input, count, error) in corpus {
        let text = String::from_utf8_lossy(&input).into_owned();
        let whole = requests([&input[..]], Limits::default());
        assert_eq!(whole.error, error, "{text:?}");
        assert_eq!(whole.messages.len(), count, "{text:?}");
        assert!(!whole.unfinished, "{text:?}");
        for at in 0..=input.len() {
            let (a, b) = input.split_at(at);
            assert_eq!(requests([a, b], Limits::default()), whole, "{text:?} {at}");
        }
        assert_eq!(requests(input.chunks(1), Limits::default()), whole);
        // No strict prefix of one message is complete.
        if count == 1 {
            for at in 0..input.len() {
                let prefix = requests([&input[..at]], Limits::default());
                assert!(prefix.messages.is_empty() && prefix.error.is_none());
            }
        }
    }
}

#[test]
fn bodies_and_trailers_have_exact_contents() {
    let input = &valid()[8].0;
    let out = requests([&input[..]], Limits::default());
    let (head, body, trailers) = &out.messages[0];
    assert_eq!(
        (head.framing, &body[..]),
        (Framing::Chunked, &b"hello world!"[..])
    );
    assert_eq!(trailers.as_ref().unwrap().get("t"), Some(&b"v"[..]));
    let absolute = &requests([&valid()[4].0[..]], Limits::default()).messages[0].0;
    assert_eq!((absolute.path(), absolute.query()), ("/x", None));
    assert_eq!(absolute.headers.get("HOST"), Some(&b"a"[..]));
    let origin = &requests([&valid()[0].0[..]], Limits::default()).messages[0].0;
    assert_eq!((origin.path(), origin.query()), ("/a", Some("b=c")));
}

/// A decision by path must see the same path in both forms, and other spellings
/// unchanged. The documentation promises this to applications.
#[test]
fn paths_lose_the_authority_and_nothing_else() {
    for path in [
        "/",
        "/a",
        "/%61",
        "/%2e%2E/a",
        "/../a",
        "/./a",
        "//a",
        "/a//",
        "/a\\b",
    ] {
        for (target, query) in [
            (path.to_owned(), None),
            (format!("http://A:80{path}?b?/c"), Some("b?/c")),
        ] {
            let input = format!("GET {target} HTTP/1.1\r\nHost: a:80\r\n\r\n");
            let head = &requests([input.as_bytes()], Limits::default()).messages[0].0;
            assert_eq!((head.path(), head.query()), (path, query), "{target}");
        }
    }
    let bare = b"GET http://a?b HTTP/1.1\r\nHost: a\r\n\r\n";
    let bare = &requests([&bare[..]], Limits::default()).messages[0].0;
    assert_eq!((bare.path(), bare.query()), ("/", Some("b")));
}

#[test]
fn each_limit_holds_at_its_boundary() {
    use ParseError::*;
    let line = |n: usize| format!("GET /{} HTTP/1.0\r\n", "a".repeat(n - 14));
    let field = |n: usize| format!("A:{}\r\n", "b".repeat(n - 2));
    let head = |lines: String| format!("GET / HTTP/1.0\r\n{lines}\r\n");
    let body = |rest: String| {
        format!("GET / HTTP/1.1\r\nHost:\r\nTransfer-Encoding: chunked\r\n\r\n{rest}")
    };
    let ext = |n: usize| format!("1;{}\r\nx\r\n", "e".repeat(n - 1));
    let end = "0\r\n\r\n";
    let cases = [
        (line(40) + "\r\n", None),
        (line(41), Some(StartLineTooLong)),
        (head(field(40)), None),
        (head(field(41)), Some(HeaderTooLong)),
        (head(field(3).repeat(4)), None),
        (head(field(3).repeat(5)), Some(TooManyHeaders)),
        // 16 bytes of request line, 102 of fields and 2 to end the head.
        (head(field(32).repeat(3)), None),
        (head(field(32).repeat(2) + &field(33)), Some(HeadTooLarge)),
        (body(ext(15).repeat(2) + end), None),
        (body(ext(15) + &ext(16)), Some(ChunkExtensionTooLong)),
        (body(ext(23)), None),
        (body(ext(24)), Some(ChunkExtensionTooLong)),
        (body(format!("0\r\n{}\r\n", field(3).repeat(4))), None),
        (
            body(format!("0\r\n{}\r\n", field(3).repeat(5))),
            Some(TooManyHeaders),
        ),
        (body(format!("0\r\n{}\r\n", field(36))), None),
        (
            body(format!("0\r\n{}\r\n", field(37))),
            Some(TrailersTooLarge),
        ),
    ];
    for (input, error) in cases {
        let whole = requests([input.as_bytes()], small());
        assert_eq!(whole.error, error, "{input:?}");
        assert_eq!(requests(input.as_bytes().chunks(1), small()), whole);
    }
    // An endless line fails without its terminator.
    assert_eq!(
        requests([&[b'A'; 41][..]], small()).error,
        Some(StartLineTooLong)
    );
}

/// Failures reproduce from the seed.
struct Random(SplitMix64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        (self.0.next_u64() % n as u64) as usize
    }
}

#[test]
fn random_mutations_parse_alike_in_one_piece_and_many() {
    const TOKENS: [&[u8]; 16] = [
        b"\r\n",
        b"\r",
        b"\n",
        b" ",
        b"\t",
        b":",
        b";",
        b"0",
        b"f",
        b",",
        b"\0",
        b"\"",
        b"chunked",
        b"Content-Length: 3\r\n",
        b"Transfer-Encoding: chunked\r\n",
        b"\r\n\r\n",
    ];
    let seeds: Vec<_> = valid()
        .into_iter()
        .map(|v| v.0)
        .chain(malformed().into_iter().map(|m| m.0))
        .collect();
    let (mut accepted, mut rejected) = (0, 0);
    for seed in 0..20_000 {
        let mut random = Random(SplitMix64::new(seed));
        let mut input = seeds[random.below(seeds.len())].clone();
        for _ in 0..random.below(4) {
            let at = random.below(input.len() + 1);
            let end = (at + random.below(4)).min(input.len());
            let token = TOKENS[random.below(TOKENS.len())];
            input.splice(at..end, token.iter().copied());
        }
        let limits = if seed % 2 == 0 {
            small()
        } else {
            Limits::default()
        };
        let whole = requests([&input[..]], limits);
        let mut pieces = Vec::new();
        let mut rest = &input[..];
        while !rest.is_empty() {
            let (piece, tail) = rest.split_at(1 + random.below(rest.len().min(9)));
            pieces.push(piece);
            rest = tail;
        }
        assert_eq!(requests(pieces, limits), whole, "seed {seed} {input:?}");
        accepted += usize::from(!whole.messages.is_empty());
        rejected += usize::from(whole.error.is_some());
    }
    assert!(
        accepted > 1_000 && rejected > 1_000,
        "{accepted} {rejected}"
    );
}

fn response(input: &[u8]) -> Result<ResponseHead, ParseError> {
    let whole = ResponseParser::new(Limits::default()).parse(input);
    for at in 0..input.len() {
        let mut parser = ResponseParser::new(Limits::default());
        let split = parser.parse(&input[..at]).and_then(|(_, head)| match head {
            None => parser.parse(&input[at..]).map(|(n, head)| (at + n, head)),
            done => Ok((at, done)),
        });
        assert_eq!(split, whole);
    }
    whole.map(|(_, head)| head.expect("complete head"))
}

#[test]
fn close_wins_over_later_keep_alive() {
    for version in ["1.0", "1.1"] {
        for value in ["Close, keep-alive", "Close\r\nConnection: keep-alive"] {
            let wire = format!("HTTP/{version} 200 OK\r\nConnection: {value}\r\n\r\n");
            assert!(!response(wire.as_bytes()).unwrap().wants_keep_alive());
        }
    }
}

#[test]
fn status_lines_and_response_framing() {
    let ok = response(b"HTTP/1.1 200 All good\r\nContent-Length: 3\r\n\r\n").unwrap();
    assert_eq!(ok.status, Status::OK);
    assert_eq!(response_framing(&Method::Get, &ok), Ok(Framing::Length(3)));
    assert_eq!(response_framing(&Method::Head, &ok), Ok(Framing::Length(0)));
    let bare = response(b"HTTP/1.0 599\r\n\r\n").unwrap();
    assert_eq!(
        response_framing(&Method::Get, &bare),
        Ok(Framing::UntilClose)
    );
    assert!(!bare.wants_keep_alive() && ok.wants_keep_alive());
    for status in ["204", "304", "100"] {
        let head = format!("HTTP/1.1 {status} \r\nContent-Length: 9\r\n\r\n");
        let head = response(head.as_bytes()).unwrap();
        assert_eq!(
            response_framing(&Method::Get, &head),
            Ok(Framing::Length(0))
        );
    }
    let both = b"HTTP/1.1 200 \r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n";
    assert_eq!(
        response_framing(&Method::Get, &response(both).unwrap()),
        Err(ParseError::AmbiguousLength)
    );
    for line in [
        "HTTP/1.1 20",
        "HTTP/1.1 2000",
        "HTTP/1.1 099 ",
        "HTTP/1.1 600 ",
        "HTTP/1.1  200",
        "HTTP/1.1 200 \0",
        "ICY 200 OK",
        "\r\nHTTP/1.1 200 ",
    ] {
        assert_eq!(
            response(format!("{line}\r\n\r\n").as_bytes()),
            Err(ParseError::InvalidStatusLine),
            "{line:?}"
        );
    }
}

#[test]
fn encoded_messages_parse_back() {
    let mut headers = Headers::new();
    headers.append("Host", "example.com").unwrap();
    headers.append("X-Text", " caf\u{e9} ").unwrap();
    let mut wire = Vec::new();
    encode_request(
        &mut wire,
        &Method::Post,
        "/p?q",
        &headers,
        BodyLength::Chunked,
        Some("close"),
    )
    .unwrap();
    encode_chunk(&mut wire, b"hello");
    encode_chunk(&mut wire, b"");
    encode_chunk(&mut wire, &[b'x'; 300]);
    let mut trailers = Headers::new();
    trailers.append("Checksum", "1").unwrap();
    trailers.append("Checksum", "2").unwrap();
    encode_last_chunk(&mut wire, &trailers).unwrap();
    let out = requests([&wire[..]], Limits::default());
    assert_eq!(out.error, None);
    let (head, body, seen) = &out.messages[0];
    assert_eq!((body.len(), seen.as_ref()), (305, Some(&trailers)));
    assert_eq!(seen.as_ref().unwrap().get_str("cHeCkSuM"), Some("1"));
    assert_eq!(head.headers.get_str("x-text"), Some("caf\u{e9}"));
    assert!(!head.wants_keep_alive());

    let mut wire = Vec::new();
    encode_response(
        &mut wire,
        Status::NOT_FOUND,
        &Headers::new(),
        BodyLength::Fixed(0),
        None,
    )
    .unwrap();
    assert_eq!(wire, b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
}

#[test]
fn dated_response_supplies_only_a_missing_date() {
    let date = "Sun, 06 Nov 1994 08:49:37 GMT";
    for supplied in [false, true] {
        let mut headers = Headers::new();
        if supplied {
            headers.append("dAtE", date).unwrap();
        }
        let mut wire = Vec::new();
        encode_dated_response(&mut wire, Status::OK, &headers, BodyLength::Fixed(0), None).unwrap();
        assert!(wire.starts_with(b"HTTP/1.1 200 OK\r\n"));
        assert!(wire.ends_with(b"Content-Length: 0\r\n\r\n"));
        let (_, head) = ResponseParser::new(Limits::default()).parse(&wire).unwrap();
        let head = head.unwrap();
        let actual = head.headers.get_only("date").unwrap();
        assert_eq!(actual.len(), date.len());
        if supplied {
            assert_eq!(actual, date);
            // The prepared line of 200 replaces no other status.
            for status in (100..=599).filter_map(Status::new) {
                let (mut dated, mut plain) = (Vec::new(), Vec::new());
                encode_dated_response(&mut dated, status, &headers, BodyLength::Fixed(0), None)
                    .unwrap();
                encode_response(&mut plain, status, &headers, BodyLength::Fixed(0), None).unwrap();
                assert_eq!(dated, plain);
            }
        }
        let before = wire.clone();
        headers.append("Content-Length", "1").unwrap();
        encode_dated_response(&mut wire, Status::OK, &headers, BodyLength::Fixed(0), None)
            .unwrap_err();
        assert_eq!(wire, before);
    }
}

#[test]
fn retention_preserves_bytes_and_visits_repeated_names_in_order() {
    let mut headers = Headers::from_pairs([("X", "drop"), ("Y", "first"), ("Y", "drop")]).unwrap();
    headers.append("y", [0xff; 64]).unwrap();
    let mut visited = Vec::new();
    headers.retain(|name| {
        visited.push(name.to_owned());
        visited.len() % 2 == 0
    });
    assert_eq!(visited, ["X", "Y", "Y", "y"]);
    assert_eq!(
        headers.iter().collect::<Vec<_>>(),
        [("Y", &b"first"[..]), ("y", &[0xff; 64][..])]
    );
    headers.remove("Y");
    assert!(headers.is_empty());
}

#[test]
fn injection_is_rejected_without_output() {
    assert_eq!(InvalidHeader::Name.to_string(), "invalid header name");
    assert_eq!(InvalidHeader::Value.to_string(), "invalid header value");
    let mut headers = Headers::new();
    for value in ["a\r\nX: y", "a\n", "a\r", "a\0b"] {
        assert_eq!(headers.append("A", value), Err(InvalidHeader::Value));
        assert_eq!(headers.set("A", value), Err(InvalidHeader::Value));
    }
    for name in ["", "A:", "A B", "A\r\nB", "\u{e9}"] {
        assert_eq!(headers.append(name, "v"), Err(InvalidHeader::Name));
    }
    assert!(headers.is_empty());
    assert!(Method::parse("GET / HTTP/1.1\r\nX:").is_none());

    let mut out = Vec::new();
    headers.set("Host", "a").unwrap();
    for target in ["/ HTTP/1.1\r\nX: y", "/ x", "", "/\u{e9}", "x"] {
        assert!(encode_request(
            &mut out,
            &Method::Get,
            target,
            &headers,
            BodyLength::None,
            None
        )
        .is_err());
    }
    headers.set("host", "b").unwrap();
    assert_eq!(headers.len(), 1);
    for name in [
        "Content-Length",
        "transfer-encoding",
        "Connection",
        "Upgrade",
    ] {
        let mut managed = headers.clone();
        managed.append(name, "1").unwrap();
        assert!(encode_response(&mut out, Status::OK, &managed, BodyLength::None, None).is_err());
        assert!(encode_last_chunk(&mut out, &managed).is_err());
    }
    let missing = Headers::new();
    assert!(encode_request(
        &mut out,
        &Method::Get,
        "/",
        &missing,
        BodyLength::None,
        None
    )
    .is_err());
    assert!(out.is_empty());
}

#[test]
fn dates_cover_leap_years() {
    for (seconds, text) in [
        (0, "Thu, 01 Jan 1970 00:00:00 GMT"),
        (784_111_777, "Sun, 06 Nov 1994 08:49:37 GMT"),
        (951_782_400, "Tue, 29 Feb 2000 00:00:00 GMT"),
        (1_709_251_199, "Thu, 29 Feb 2024 23:59:59 GMT"),
        (4_107_542_400, "Mon, 01 Mar 2100 00:00:00 GMT"),
    ] {
        assert_eq!(http_date(UNIX_EPOCH + Duration::from_secs(seconds)), text);
    }
}

#[test]
fn connection_value_must_be_valid_before_any_output() {
    let mut headers = Headers::new();
    headers.append("Host", "localhost").unwrap();
    let mut out = b"existing".to_vec();
    for invalid in ["close\r", "close\n", "\0", "\x7f"] {
        assert_eq!(
            encode_request(
                &mut out,
                &Method::Get,
                "/",
                &headers,
                BodyLength::None,
                Some(invalid)
            ),
            Err(InvalidHeader::Value)
        );
        assert_eq!(
            encode_response(
                &mut out,
                Status::OK,
                &headers,
                BodyLength::Fixed(0),
                Some(invalid)
            ),
            Err(InvalidHeader::Value)
        );
        assert_eq!(out, b"existing");
    }
}

#[test]
fn encoded_response_splits_preserve_the_next_message() {
    let tail = b"HTTP/1.1 204 No Content\r\n\r\n";
    let payload = b"part\r\n0\r\n\r\ntwo";
    let fixed = BodyLength::Fixed(payload.len() as u64);
    for mode in [fixed, BodyLength::Chunked] {
        let mut wire = Vec::new();
        encode_response(&mut wire, Status::OK, &Headers::new(), mode, None).unwrap();
        let head_end = wire.len();
        if mode == fixed {
            wire.extend_from_slice(payload);
        } else {
            for piece in payload.chunks(4) {
                encode_chunk(&mut wire, piece);
            }
            encode_last_chunk(&mut wire, &Headers::new()).unwrap();
        }
        let end = wire.len();
        wire.extend_from_slice(tail);

        for at in 0..=wire.len() {
            let mut parser = ResponseParser::new(Limits::default());
            let (mut pos, first) = parser.parse(&wire[..at]).unwrap();
            let head = first.unwrap_or_else(|| {
                assert_eq!(pos, at);
                let (n, head) = parser.parse(&wire[pos..]).unwrap();
                pos += n;
                head.unwrap()
            });
            assert_eq!(pos, head_end);
            let framing = response_framing(&Method::Get, &head).unwrap();
            for cap in [1, 3, usize::MAX] {
                let mut decoder = BodyDecoder::new(framing, Limits::default());
                let mut cursor = pos;
                let mut data = Vec::new();
                while !decoder.is_done() {
                    let bound = if cursor < at { at } else { wire.len() };
                    let (used, event) = decoder.decode(&wire[cursor..bound], cap).unwrap();
                    assert!(used > 0 && used <= bound - cursor);
                    cursor += used;
                    match event {
                        BodyEvent::Data(bytes) => {
                            assert!(!bytes.is_empty() && bytes.len() <= cap);
                            data.extend_from_slice(bytes);
                        }
                        BodyEvent::NeedInput => assert_eq!(cursor, bound),
                        BodyEvent::End => assert_eq!(cursor, end),
                    }
                }
                assert_eq!(data, payload);
                assert_eq!(&wire[cursor..], tail);
                assert_eq!(decoder.decode(tail, cap).unwrap(), (0, BodyEvent::End));
            }
        }
    }
}

#[test]
fn wire_numbers_accept_u64_max_and_reject_the_next_integer() {
    let mut wire = Vec::new();
    encode_response(
        &mut wire,
        Status::OK,
        &Headers::new(),
        BodyLength::Fixed(u64::MAX),
        None,
    )
    .unwrap();
    let head = response(&wire).unwrap();
    assert_eq!(
        response_framing(&Method::Get, &head),
        Ok(Framing::Length(u64::MAX))
    );
    // Narrowing before taking the minimum would make the first read empty on 32-bit.
    let mut body = BodyDecoder::new(Framing::Length(1 << 32), Limits::default());
    assert_eq!(body.decode(b"ab", 1).unwrap(), (1, BodyEvent::Data(b"a")));
    assert!(!body.is_done());
    for digits in ["18446744073709551616", "12A", "", "-1"] {
        let wire = format!("HTTP/1.1 200 OK\r\nContent-Length: {digits}\r\n\r\n");
        let head = response(wire.as_bytes()).unwrap();
        assert_eq!(
            response_framing(&Method::Get, &head),
            Err(ParseError::InvalidContentLength)
        );
    }
    let mut decoder = ChunkedDecoder::new(Limits::default());
    for byte in b"0000fFfFfFfFfFfFfFfF\r\n" {
        assert_eq!(
            decoder.decode(&[*byte], 1).unwrap(),
            (1, BodyEvent::NeedInput)
        );
    }
    assert_eq!(
        decoder.decode(b"ab", 1).unwrap(),
        (1, BodyEvent::Data(b"a"))
    );
    let mut decoder = ChunkedDecoder::new(Limits::default());
    assert_eq!(
        decoder.decode(b"10000000000000000\r\n", 1),
        Err(ParseError::InvalidChunkSize)
    );
}

#[test]
fn numeric_wire_output_matches_decimal_and_lowercase_hex_formatting() {
    let mut values = vec![0u64, 1, u64::MAX - 1, u64::MAX];
    for base in [10u64, 16u64] {
        let mut power = 1u64;
        while let Some(next) = power.checked_mul(base) {
            values.extend_from_slice(&[next - 1, next, next + 1]);
            power = next;
        }
    }
    for value in values {
        let mut out = b"prefix".to_vec();
        encode_response(
            &mut out,
            Status::OK,
            &Headers::new(),
            BodyLength::Fixed(value),
            None,
        )
        .unwrap();
        let expected = format!("prefixHTTP/1.1 200 OK\r\nContent-Length: {value}\r\n\r\n");
        assert_eq!(out, expected.as_bytes());
    }
    for len in [0, 1, 9, 10, 15, 16, 255, 256, 4095, 4096, 65535, 65536] {
        let mut out = b"prefix".to_vec();
        let data = vec![b'x'; len];
        encode_chunk(&mut out, &data);
        let mut expected = b"prefix".to_vec();
        if len != 0 {
            expected.extend_from_slice(format!("{len:x}\r\n").as_bytes());
            expected.extend_from_slice(&data);
            expected.extend_from_slice(b"\r\n");
        }
        assert_eq!(out, expected);
    }
}

#[test]
fn brackets_contain_only_ipv6_addresses() {
    let host = |host: &str| {
        let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
        requests([request.as_bytes()], Limits::default()).error
    };
    for valid in ["[::1]", "[::]:80", "[2001:DB8::1]", "[::ffff:127.0.0.1]:"] {
        assert_eq!(host(valid), None, "{valid}");
    }
    for invalid in [
        "[]",
        "[x]",
        "[localhost]",
        "[127.0.0.1]",
        "[:]",
        "[1::2::3]",
        "[v1.a]",
        "[::1%25lo]",
        "[::1]80",
        "[::1]:x",
        "a[::1]",
        "[[::1]]",
    ] {
        assert_eq!(host(invalid), Some(ParseError::InvalidHost), "{invalid}");
    }
}

#[test]
fn entity_tags_compare_exactly_and_weakly() {
    let list = |value: &str| Headers::from_pairs([("If-None-Match", value)]).unwrap();
    for (value, etag, matches) in [
        (r#""a""#, r#""a""#, true),
        (r#""A""#, r#""a""#, false),
        (r#""x", W/"a""#, r#""a""#, true),
        (r#""a""#, r#"W/"a""#, true),
        (r#""x,"a",y""#, r#""a""#, false),
        (r#""x, y","a""#, r#""a""#, true),
        (r#""x, y""#, r#""x, y""#, true),
        ("*", r#""a""#, true),
        ("a", r#""a""#, false),
        (r#""a"#, r#""a""#, false),
        ("", r#""a""#, false),
    ] {
        assert_eq!(
            list(value).matches_etag("if-none-match", etag),
            matches,
            "{value}"
        );
    }
    assert!(!Headers::new().matches_etag("If-None-Match", "\"a\""));
}

#[test]
fn statuses_can_be_constants() {
    const TEAPOT: Status = Status::from_static(418);
    assert_eq!((TEAPOT.code(), TEAPOT.reason()), (418, ""));
    assert_eq!(Status::MISDIRECTED_REQUEST.code(), 421);
    assert!(Status::new(99).is_none() && Status::new(600).is_none());
}

#[test]
fn received_fields_can_be_extended() {
    let input =
        b"POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nSum: 1\r\n\r\n";
    let (used, head) = RequestParser::new(Limits::default()).parse(input).unwrap();
    let mut head = head.unwrap();
    let framing = head.framing;
    let mut body = BodyDecoder::new(framing, Limits::default());
    let mut rest = &input[used..];
    while !body.is_done() {
        assert!(body.trailers().is_none());
        let (used, _) = body.decode(rest, 7).unwrap();
        rest = &rest[used..];
    }
    let mut trailers = body.trailers().unwrap().clone();
    assert_ne!(trailers, Headers::from_pairs([("Sum", "2")]).unwrap());
    // The buffer of a parser ends with the start of a line that never came.
    for (fields, count) in [(&mut head.headers, 2), (&mut trailers, 1)] {
        fields.append("Added", "x").unwrap();
        assert_eq!(fields.len(), count + 1);
        assert_eq!(fields.get("Added"), Some(&b"x"[..]));
        assert_eq!(fields.iter().last(), Some(("Added", &b"x"[..])));
    }
}

#[test]
fn parse_errors_name_their_status_and_cause() {
    use ParseError::*;
    for (error, code) in [
        (StartLineTooLong, 414),
        (HeaderTooLong, 431),
        (TooManyHeaders, 431),
        (HeadTooLarge, 431),
        (TrailersTooLarge, 431),
        (UnsupportedTransferEncoding, 501),
        (UnsupportedVersion, 505),
        (InvalidHost, 400),
        (InvalidChunkSize, 400),
    ] {
        assert_eq!(error.status().code(), code, "{error:?}");
        assert!(error.to_string().contains(&format!("{error:?}")));
    }
}

/// A parser is printed with its progress, but never with what it has received.
#[test]
fn a_printed_parser_keeps_secrets() {
    let mut head = RequestParser::new(Limits::default());
    head.parse(b"GET /?key=hunter2 HTTP/1.1\r\nCookie: hunter2")
        .unwrap();
    let head = format!("{head:?}");
    assert!(head.contains("started: true"), "{head}");

    let mut body = BodyDecoder::new(Framing::Chunked, Limits::default());
    body.decode(b"1;key=hunter2", 1).unwrap();
    let body = format!("{body:?}");
    assert!(body.contains(" bytes)"), "{body}");

    for text in [head, body] {
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("104, 117, 110"), "{text}");
    }
}

#[test]
fn every_method_has_its_own_variant() {
    use Method::*;
    for (name, method, idempotent) in [
        ("GET", Get, true),
        ("HEAD", Head, true),
        ("POST", Post, false),
        ("PUT", Put, true),
        ("DELETE", Delete, true),
        ("CONNECT", Connect, false),
        ("OPTIONS", Options, true),
        ("TRACE", Trace, true),
        ("PATCH", Patch, false),
    ] {
        assert_eq!(Method::parse(name), Some(method.clone()));
        assert_eq!(method.as_str(), name);
        assert_eq!(method.is_idempotent(), idempotent, "{name}");
    }
    // The name is case-sensitive.
    assert!(matches!(Method::parse("post"), Some(Other(_))));
}
