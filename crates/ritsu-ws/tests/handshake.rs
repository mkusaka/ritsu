use ritsu_ws::handshake::{
    accept_key, ClientHandshake, ClientRequest, HandshakeError, HeadError, OriginPolicy, Rejection,
    RequestHead, RequestReader, Scheme, ServerOptions, UpgradeRequest,
};

const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
type Headers<'a> = Vec<(&'a str, &'a str)>;

fn valid() -> Headers<'static> {
    vec![
        ("Host", "example.com:8080"),
        ("upgrade", "WebSocket"),
        ("Connection", "keep-alive, Upgrade"),
        ("Sec-WebSocket-Key", KEY),
        ("Sec-WebSocket-Version", "13"),
    ]
}

fn respond(
    options: &ServerOptions,
    method: &str,
    headers: &Headers<'_>,
) -> Result<ritsu_ws::handshake::Upgrade, Rejection> {
    let headers = headers.iter().map(|(n, v)| (*n, v.as_bytes()));
    options.respond(&UpgradeRequest::new(method, "/chat?x=1", headers))
}

fn with<'a>(name: &str, value: Option<&'a str>) -> Headers<'a> {
    let mut headers: Headers<'a> = valid();
    let at = headers.iter().position(|(n, _)| *n == name).unwrap();
    match value {
        Some(value) => headers[at].1 = value,
        None => drop(headers.remove(at)),
    }
    headers
}

#[test]
fn server_accepts_a_valid_request() {
    assert_eq!(accept_key(KEY), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    let mut headers = valid();
    // An extension offer is ignored, never an error.
    headers.push(("Sec-WebSocket-Extensions", "permessage-deflate"));
    headers.push(("Content-Length", "0"));
    let upgrade = respond(&ServerOptions::default(), "GET", &headers).unwrap();
    assert_eq!((upgrade.status(), &upgrade.protocol), (101, &None));
    assert_eq!(
        String::from_utf8(upgrade.to_bytes()).unwrap(),
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n"
    );
}

#[test]
fn server_rejects_invalid_requests() {
    let options = ServerOptions::default();
    let cases = [
        (with("Host", None), Rejection::Header("Host")),
        (with("Host", Some("")), Rejection::Header("Host")),
        (with("Host", Some("a@b")), Rejection::Header("Host")),
        (with("upgrade", None), Rejection::Header("Upgrade")),
        (with("upgrade", Some("h2c")), Rejection::Header("Upgrade")),
        (
            with("Connection", Some("close")),
            Rejection::Header("Connection"),
        ),
        (
            with("Sec-WebSocket-Key", None),
            Rejection::Header("Sec-WebSocket-Key"),
        ),
        // 15 bytes, missing padding, not base64.
        (
            with("Sec-WebSocket-Key", Some("AAAAAAAAAAAAAAAAAAAA")),
            Rejection::Header("Sec-WebSocket-Key"),
        ),
        (
            with("Sec-WebSocket-Key", Some("dGhlIHNhbXBsZSBub25jZQ")),
            Rejection::Header("Sec-WebSocket-Key"),
        ),
        (
            with("Sec-WebSocket-Key", Some("!!!!")),
            Rejection::Header("Sec-WebSocket-Key"),
        ),
        (with("Sec-WebSocket-Version", None), Rejection::Version),
        (with("Sec-WebSocket-Version", Some("8")), Rejection::Version),
    ];
    for (headers, rejection) in cases {
        assert_eq!(respond(&options, "GET", &headers), Err(rejection));
    }
    for (name, value, rejection) in [
        ("host", "other", Rejection::Header("Host")),
        (
            "Sec-WebSocket-Key",
            KEY,
            Rejection::Header("Sec-WebSocket-Key"),
        ),
        (
            "Sec-WebSocket-Version",
            "13",
            Rejection::Header("Sec-WebSocket-Version"),
        ),
        (
            "Sec-WebSocket-Protocol",
            "a, a",
            Rejection::Header("Sec-WebSocket-Protocol"),
        ),
        (
            "Sec-WebSocket-Protocol",
            "a b",
            Rejection::Header("Sec-WebSocket-Protocol"),
        ),
        ("Content-Length", "5", Rejection::Body),
        ("Transfer-Encoding", "chunked", Rejection::Body),
        ("Origin", "http://evil.example", Rejection::Origin),
    ] {
        let mut headers = valid();
        headers.push((name, value));
        assert_eq!(respond(&options, "GET", &headers), Err(rejection), "{name}");
    }
    assert_eq!(respond(&options, "POST", &valid()), Err(Rejection::Method));
    assert_eq!(respond(&options, "get", &valid()), Err(Rejection::Method));
    let bad = UpgradeRequest::new("GET", "/a b", []);
    assert_eq!(options.respond(&bad), Err(Rejection::Target));
    let text = String::from_utf8(Rejection::Version.to_bytes()).unwrap();
    assert!(text.starts_with("HTTP/1.1 426 ") && text.contains("Sec-WebSocket-Version: 13\r\n"));
    assert_eq!(Rejection::Origin.status(), 403);
}

#[test]
fn a_target_is_a_path_or_a_uri_of_this_host() {
    let options = ServerOptions::default();
    let answer = |target: &str, host: &str| {
        let mut headers = valid();
        headers[0].1 = host;
        let headers = headers.iter().map(|(n, v)| (*n, v.as_bytes()));
        options
            .respond(&UpgradeRequest::new("GET", target, headers))
            .map(drop)
    };
    for (target, host) in [
        ("/", "a"),
        ("//b/c?d=http://e", "a:80"),
        ("http://a/chat", "A"),
        ("wss://[::1]:8443?x", "[::1]:8443"),
    ] {
        assert_eq!(answer(target, host), Ok(()), "{target}");
    }
    let path = |target| UpgradeRequest::new("GET", target, []).path();
    assert_eq!(["/a?b", "http://a/a?b"].map(path), ["/a"; 2]);
    // Without a path, a check of its beginning would overlook these.
    for target in [
        "*",
        "chat",
        "admin/x",
        "a:80",
        "?x",
        "http://b/",
        "http:///",
        "://a/",
        "1://a/",
    ] {
        assert_eq!(answer(target, "a"), Err(Rejection::Target), "{target}");
    }
    for host in [
        "", ":80", "a:80:80", "a:b", "[x]", "[::1", "::1", "a b", "u@a", "a/b", "\"a\"",
    ] {
        assert_eq!(answer("/", host), Err(Rejection::Header("Host")), "{host}");
    }
}

#[test]
fn origin_policies() {
    let run = |policy, origin: Option<&'static str>| {
        let mut headers = valid();
        headers.extend(origin.map(|origin| ("Origin", origin)));
        let options = ServerOptions {
            origin: policy,
            ..Default::default()
        };
        respond(&options, "GET", &headers).is_ok()
    };
    assert!(run(OriginPolicy::SameHost, None));
    assert!(run(
        OriginPolicy::SameHost,
        Some("https://EXAMPLE.com:8080")
    ));
    for origin in [
        "https://example.com",
        "https://example.com:8080.evil",
        "https://evil/example.com:8080",
        "null",
        "",
    ] {
        assert!(!run(OriginPolicy::SameHost, Some(origin)), "{origin}");
        assert!(run(OriginPolicy::Any, Some(origin)));
    }
    let custom = || {
        OriginPolicy::Custom(Box::new(|origin, request| {
            assert_eq!(request.target(), "/chat?x=1");
            origin == Some("https://app.example")
        }))
    };
    assert!(run(custom(), Some("https://app.example")));
    assert!(!run(custom(), None));
}

#[test]
fn schemes_and_default_ports() {
    use Scheme::{Http, Https};
    let run = |policy, host, origin| {
        let mut headers = with("Host", Some(host));
        headers.push(("Origin", origin));
        let options = ServerOptions {
            origin: policy,
            ..Default::default()
        };
        respond(&options, "GET", &headers).is_ok()
    };
    for (host, origin, http, https) in [
        ("a.example", "https://a.example", false, true),
        ("a.example", "http://a.example", true, false),
        ("a.example:443", "https://a.example", false, true),
        ("a.example", "http://A.example:80", true, false),
        ("a.example:80", "https://a.example", false, false),
        ("a.example", "http://a.example:8080", false, false),
        ("[::1]:9001", "http://[::1]:9001", true, false),
        ("[::1]", "https://[::1]", false, true),
        ("[::1]", "https://[::2]", false, false),
        ("a.example", "ftp://a.example", false, false),
        ("a.example", "a.example", false, false),
    ] {
        assert_eq!(run(OriginPolicy::SameOrigin(Http), host, origin), http);
        assert_eq!(run(OriginPolicy::SameOrigin(Https), host, origin), https);
        let either = http || https;
        assert_eq!(
            run(OriginPolicy::SameHost, host, origin),
            either,
            "{origin}"
        );
    }
}

#[test]
fn known_hosts_stop_dns_rebinding() {
    let run = |hosts: &[&str], host, origin: Option<&'static str>| {
        let mut headers = with("Host", Some(host));
        headers.extend(origin.map(|origin| ("Origin", origin)));
        let options = ServerOptions {
            hosts: hosts.iter().map(|host| host.to_string()).collect(),
            ..Default::default()
        };
        respond(&options, "GET", &headers).map(|_| ())
    };
    let rebound = Some("http://evil.example:9001");
    // Both headers agree, so the origin policy alone accepts the request.
    assert_eq!(run(&[], "evil.example:9001", rebound), Ok(()));
    let local = ["localhost", "127.0.0.1", "[::1]"];
    let refused = Err(Rejection::UnknownHost);
    assert_eq!(run(&local, "evil.example:9001", rebound), refused);
    assert_eq!(run(&local, "evil.example", None), refused);
    for host in [
        "LOCALHOST:9001",
        "localhost",
        "127.0.0.1:1",
        "[::1]:9001",
        "[::1]",
    ] {
        assert_eq!(run(&local, host, None), Ok(()), "{host}");
    }
    assert_eq!(run(&["a.example:8443"], "a.example:8443", None), Ok(()));
    assert_eq!(run(&["a.example:8443"], "a.example", None), refused);
    assert_eq!(Rejection::UnknownHost.status(), 403);
}

#[test]
fn server_prefers_its_own_protocol_order() {
    let options = ServerOptions {
        protocols: vec!["v2".into(), "v1".into()],
        ..Default::default()
    };
    let mut headers = valid();
    headers.push(("Sec-WebSocket-Protocol", "v0, v1"));
    headers.push(("Sec-WebSocket-Protocol", "v2"));
    let upgrade = respond(&options, "GET", &headers).unwrap();
    assert_eq!(upgrade.protocol.as_deref(), Some("v2"));
    assert!(upgrade
        .headers()
        .contains(&("Sec-WebSocket-Protocol", "v2".into())));
    headers.truncate(5);
    headers.push(("Sec-WebSocket-Protocol", "V2"));
    assert_eq!(respond(&options, "GET", &headers).unwrap().protocol, None);
}

fn read_request(bytes: &[u8]) -> Result<Option<(usize, RequestHead)>, HeadError> {
    RequestReader::new().feed(bytes)
}

fn client() -> ClientHandshake {
    ClientRequest::new("example.com", "/chat")
        .protocol("v1")
        .protocol("v2")
        .start()
        .unwrap()
}

fn answer(handshake: &ClientHandshake) -> Vec<u8> {
    let (used, head) = read_request(handshake.request()).unwrap().unwrap();
    assert_eq!(used, handshake.request().len());
    let options = ServerOptions {
        protocols: vec!["v2".into()],
        ..Default::default()
    };
    options.respond(&head.as_request()).unwrap().to_bytes()
}

#[test]
fn client_and_server_agree_at_every_split() {
    let mut bytes = answer(&client());
    let head = bytes.len();
    bytes.extend(b"\x81\x00");
    for cut in 0..=bytes.len() {
        let mut handshake = client();
        let mut bytes = answer(&handshake);
        bytes.extend(b"\x81\x00");
        let (left, right) = bytes.split_at(cut);
        let expected = |used| Some((used, Some("v2".to_owned())));
        match handshake.feed(left).unwrap() {
            None => assert_eq!(handshake.feed(right).unwrap(), expected(head - cut)),
            done => assert_eq!(done, expected(head)),
        }
    }
}

#[test]
fn client_rejects_invalid_responses() {
    let check = |edit: &dyn Fn(String) -> String| {
        let mut handshake = client();
        let text = String::from_utf8(answer(&handshake)).unwrap();
        let edited = edit(text.clone());
        assert_ne!(text, edited);
        handshake.feed(edited.as_bytes()).unwrap_err()
    };
    let add = |line: &'static str| {
        check(&move |text| text.replacen("\r\n", &format!("\r\n{line}\r\n"), 1))
    };
    let swap = |from: &'static str, to: &'static str| check(&move |text| text.replace(from, to));
    let header = |error, expected| {
        assert!(
            matches!(error, HandshakeError::Header(name) if name == expected),
            "{error:?}"
        );
    };
    header(swap("Upgrade: websocket", "Upgrade: h2c"), "Upgrade");
    header(
        swap("Connection: Upgrade", "Connection: close"),
        "Connection",
    );
    header(swap("-Accept: ", "-Accept: x"), "Sec-WebSocket-Accept");
    header(swap("-Accept: ", "-Other: "), "Sec-WebSocket-Accept");
    header(
        swap("Protocol: v2", "Protocol: v3"),
        "Sec-WebSocket-Protocol",
    );
    header(add("Sec-WebSocket-Protocol: v1"), "Sec-WebSocket-Protocol");
    header(add("Sec-WebSocket-Accept: a"), "Sec-WebSocket-Accept");
    header(
        add("Sec-WebSocket-Extensions: x"),
        "Sec-WebSocket-Extensions",
    );
    assert!(matches!(
        swap("101 Switching Protocols", "302 Found"),
        HandshakeError::Status(302)
    ));
    for (from, to) in [
        ("HTTP/1.1", "HTTP/1.0"),
        ("HTTP/1.1", "ICY"),
        ("101", "1010"),
        ("101", "+10"),
    ] {
        assert!(
            matches!(swap(from, to), HandshakeError::Head(HeadError::StartLine)),
            "{to}"
        );
    }
    let mut handshake = client();
    assert!(matches!(
        handshake.feed(&[b'a'; 20_000]),
        Err(HandshakeError::Head(HeadError::TooLarge))
    ));
}

#[test]
fn client_request_cannot_inject_lines() {
    let base = || ClientRequest::new("a", "/");
    for request in [
        ClientRequest::new("a\r\nX: y", "/"),
        ClientRequest::new("", "/"),
        ClientRequest::new("user@host", "/"),
        ClientRequest::new("a", "chat"),
        ClientRequest::new("a", "/ HTTP/1.1\r\nX: y"),
        ClientRequest::new("a", "/#fragment"),
        base().origin("x\r\ny: z"),
        base().protocol("a,b"),
        base().protocol("a").protocol("a"),
        base().header("X", "a\nb"),
        base().header("X:", "a"),
        base().header("Host", "b"),
        base().header("Sec-WebSocket-Extensions", "x"),
    ] {
        assert!(matches!(
            request.start(),
            Err(HandshakeError::InvalidRequest(_))
        ));
    }
}

#[test]
fn request_reader_is_strict() {
    assert!(read_request(b"GET / HTTP/1.1\r\nHost: a\r\n")
        .unwrap()
        .is_none());
    for bytes in [
        &b"GET / HTTP/1.0\r\n\r\n"[..],
        b"GET  / HTTP/1.1\r\n\r\n",
        b"GET / HTTP/1.1 \r\n\r\n",
        b"GET /\r\n\r\n",
        b"\r\n\r\n\r\n",
        b"G@T / HTTP/1.1\r\n\r\n",
    ] {
        assert_eq!(read_request(bytes), Err(HeadError::StartLine));
    }
}

/// The parser is the one of ritsu-http. These are the only requests that it
/// accepts and this crate refuses on purpose.
#[test]
fn rules_beyond_those_of_the_parser() {
    let head = |version: &str, field: &str| {
        let mut parser = ritsu_http_proto::RequestParser::new(Default::default());
        let head = format!(
            "GET / HTTP/1.{version}\r\nHost: a\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{field}\r\n"
        );
        assert!(parser.parse(head.as_bytes()).unwrap().1.is_some());
        read_request(head.as_bytes()).map(|head| {
            let (_, head) = head.unwrap();
            let options = ServerOptions::default();
            options.respond(&head.as_request()).map(|_| ())
        })
    };
    assert_eq!(head("1", ""), Ok(Ok(())));
    assert_eq!(head("2", ""), Ok(Ok(())));
    // HTTP/1.0 has no upgrades.
    assert_eq!(head("0", ""), Err(HeadError::StartLine));
    // A handshake needs no large cookies.
    let large = format!("A: {}\r\n", "a".repeat(8000)).repeat(3);
    assert_eq!(head("1", &large), Err(HeadError::TooLarge));
    // Frames follow the head, so a body would be read as frames.
    for body in ["Content-Length: 5\r\n", "Transfer-Encoding: chunked\r\n"] {
        assert_eq!(head("1", body), Ok(Err(Rejection::Body)));
    }
}
