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
