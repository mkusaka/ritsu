use ritsu_http::{ClientConfig, ServeConfig};
use std::time::{Duration, UNIX_EPOCH};

#[test]
fn status_and_date_boundaries() {
    use ritsu_http::proto::{http_date, Status};
    assert_eq!(
        http_date(UNIX_EPOCH - Duration::from_secs(1)),
        http_date(UNIX_EPOCH)
    );
    for code in 100..=599 {
        assert_eq!(Status::from_static(code).is_informational(), code < 200);
        assert_eq!(
            Status::from_static(code).is_bodiless(),
            matches!(code, 100..=199 | 204 | 304)
        );
        assert_eq!(Some(Status::from_static(code)), Status::new(code));
    }
    for code in [0, 99, 600, u16::MAX] {
        assert!(Status::new(code).is_none());
        assert!(std::panic::catch_unwind(|| Status::from_static(code)).is_err());
    }
}

#[test]
fn tokens_are_case_insensitive_but_not_substrings() {
    let mut fields = ritsu_http::proto::Headers::new();
    fields.append("Connection", "keep-alive").unwrap();
    fields.append("connection", "foo, Upgrade").unwrap();
    assert!(fields.has_token("CONNECTION", "UPGRADE"));
    assert!(!fields.has_token("connection", "grade"));
    assert_eq!(fields.get_only("connection"), None);
    assert_eq!(
        fields.get_all("Connection").collect::<Vec<_>>(),
        [b"keep-alive".as_slice(), b"foo, Upgrade"]
    );
    fields.set("x-name", [0xff]).unwrap();
    assert_eq!(fields.get_only("X-Name"), None);
    fields.set("x-name", "single").unwrap();
    assert_eq!(fields.get_only("X-Name"), Some("single"));
}

#[test]
fn a_named_origin_uses_only_the_supplied_resolver() {
    use ritsu::{fs::FileSystem, LocalExecutor};
    use ritsu_http::{Connect, TcpConnector, Url};
    use std::{io::ErrorKind, sync::Arc};

    LocalExecutor::new().run_until(async {
        let url = Url::parse("http://example.invalid/").unwrap();
        let plain = TcpConnector::new();
        assert_eq!(
            plain.connect(url.origin()).await.err().unwrap().kind(),
            ErrorKind::Unsupported
        );
        let fs = Arc::new(FileSystem::new(1, 1).unwrap());
        fs.drain().await.unwrap();
        let configured = TcpConnector::with_resolver(fs);
        assert_eq!(
            configured.connect(url.origin()).await.err().unwrap().kind(),
            ErrorKind::BrokenPipe
        );
    });
}

#[test]
fn a_zero_listener_limit_fails_before_accept() {
    use ritsu::{io::TcpListener, sync::CancellationToken, Runtime};
    let runtime = Runtime::new(1, 1).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let mut config = ServeConfig::default();
    config.max_connections = 0;
    let result = runtime.block_on(ritsu::time::timeout(
        Duration::ZERO,
        ritsu_http::serve(
            listener,
            runtime.spawner(),
            config,
            CancellationToken::new(),
            |_| async { Ok(()) },
        ),
    ));
    assert_eq!(
        result.unwrap().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn documented_server_limits_and_redirect_policy() {
    use ritsu_http::{Scheme, Url};
    for (url, scheme, port) in [
        ("http://example.org", Scheme::Http, 80),
        ("https://example.org", Scheme::Https, 443),
    ] {
        let url = Url::parse(url).unwrap();
        assert_eq!(url.origin().scheme(), scheme);
        assert_eq!(url.origin().port(), port);
    }
    let serve = ServeConfig::default();
    assert_eq!(
        ritsu_http_replay::ServeConfig::default().protocol_budget,
        512 << 20
    );
    let c = serve.connection;
    assert_eq!(c.idle_timeout, Duration::from_secs(60));
    assert_eq!(c.max_connection_age, Duration::from_secs(3600));
    assert_eq!(c.header_timeout, Duration::from_secs(10));
    assert_eq!(c.max_body_bytes, Some(1 << 20));
    assert_eq!(c.body_total_timeout, Duration::from_secs(600));
    for rate in [c.min_body_rate, c.min_response_rate] {
        let rate = rate.unwrap();
        assert_eq!(rate.bytes_per_second, 240);
        assert_eq!(rate.grace, Duration::from_secs(30));
    }
    assert_eq!(ClientConfig::default().max_redirects, 0);
}

#[test]
fn only_a_request_skips_a_leading_blank_line() {
    use ritsu_http::proto::{Limits, RequestParser, ResponseParser};
    let mut request = RequestParser::new(Limits::default());
    request.parse(b"\r\n").unwrap();
    assert!(!request.is_partial());
    request.parse(b"GET / HTTP/1.1\r\nHost: a\r\n").unwrap();
    assert!(request.is_partial());
    let (_, head) = request
        .parse(b"Connection: Upgrade\r\nUpgrade: chat\r\n\r\n")
        .unwrap();
    let head = head.unwrap();
    assert_eq!(head.version, ritsu_http::proto::Version::Http11);
    assert!(head.wants_keep_alive());
    assert!(head.offers_upgrade("chat"));
    assert!(!head.offers_upgrade("hat"));
    assert!(!request.is_partial());

    let mut response = ResponseParser::new(Limits::default());
    let error = response.parse(b"\r\n").unwrap_err();
    assert_eq!(error, ritsu_http::proto::ParseError::InvalidStatusLine);
    assert_eq!(
        response.parse(b"HTTP/1.1 200 OK\r\n\r\n").unwrap_err(),
        error
    );
    let mut response = ResponseParser::new(Limits::default());
    assert!(!response.is_partial());
    response.parse(b"HTTP/1.1 200 OK\r\n").unwrap();
    assert!(response.is_partial());
    let (_, head) = response.parse(b"Connection: close\r\n\r\n").unwrap();
    assert!(!head.unwrap().wants_keep_alive());
    assert!(!response.is_partial());
}

#[test]
fn end_of_input_distinguishes_truncation_from_close_delimiting() {
    use ritsu_http::proto::{BodyDecoder, ChunkedDecoder, Framing, Limits};
    let mut fixed = BodyDecoder::new(Framing::Length(3), Limits::default());
    assert_eq!(fixed.decode(b"abc", 2).unwrap().0, 2);
    assert_eq!(fixed.remaining(), Some(1));
    assert!(!fixed.end_input());
    assert!(!fixed.is_done());
    let mut eof = BodyDecoder::new(Framing::UntilClose, Limits::default());
    assert_eq!(eof.remaining(), None);
    assert!(!eof.is_done());
    assert!(eof.end_input());
    assert!(eof.is_done());
    let mut chunked = ChunkedDecoder::new(Limits::default());
    chunked.decode(b"0\r\nX: y\r\n", 1).unwrap();
    assert!(!chunked.is_done());
    assert_eq!(chunked.decode(b"\r\nnext", 1).unwrap().0, 2);
    assert!(chunked.is_done());
}
