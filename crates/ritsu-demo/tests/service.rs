//! Behavior of the real binary, one feature at a time.
#![cfg(unix)]
mod common;

use common::{metric, read, Server, Site, Web};
use ritsu::{
    io::{IoDriver, SocketBuilder, TcpStream},
    stream::unfold,
    time::{sleep, timeout},
    LocalExecutor,
};
use ritsu_http::{
    proto::{Headers, Method},
    Body,
};
use ritsu_ws::{handshake::ClientRequest, CloseCode, Config, Message, WebSocket};
use std::{
    future::Future,
    sync::{Condvar, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LIMIT: Duration = Duration::from_secs(60);

fn run<T>(test: impl Future<Output = T>) -> T {
    let limited = timeout(LIMIT * 2, test);
    LocalExecutor::new().run_until(limited).expect("timeout")
}

struct Answer {
    status: u16,
    headers: Headers,
    body: String,
}

async fn send(web: &Web, method: Method, url: &str, body: impl Into<Body>) -> Answer {
    send_with(web, method, url, Headers::new(), body).await
}

async fn send_with(
    web: &Web,
    method: Method,
    url: &str,
    headers: Headers,
    body: impl Into<Body>,
) -> Answer {
    let mut response = web.request(method, url, headers, body).await.unwrap();
    let body = response.read_to_end(1 << 20).await.unwrap();
    Answer {
        status: response.head().status.code(),
        headers: response.head().headers.clone(),
        body: String::from_utf8(body).unwrap(),
    }
}

/// Send bytes as they are and return everything until the end.
async fn raw(server: &Server, text: &str) -> String {
    let mut stream = TcpStream::connect(server.http).await.unwrap();
    stream.write_all(text.as_bytes()).await.unwrap();
    let (mut all, mut piece) = (Vec::new(), [0; 4096]);
    while let Ok(n @ 1..) = stream.read(&mut piece).await {
        all.extend_from_slice(&piece[..n]);
    }
    String::from_utf8(all).unwrap()
}

/// Poll the metrics until this one reaches a value.
async fn reaches(web: &Web, server: &Server, name: &str, value: u64) {
    loop {
        let page = send(web, Method::Get, &server.url(false, "/metrics"), "").await;
        if metric(&page.body, name) >= value {
            return;
        }
        sleep(Duration::from_millis(20)).await;
    }
}

async fn join(server: &Server, name: &str) -> WebSocket<TcpStream> {
    // A small window, so that a client that does not read is noticed early.
    let socket = SocketBuilder::new().recv_buffer_size(4096);
    let stream = socket.connect(server.http).await.unwrap();
    let request = ClientRequest::new(server.http.to_string(), format!("/chat?name={name}"));
    ritsu_ws::connect(stream, &request, Config::default())
        .await
        .unwrap()
}

async fn text(socket: &mut WebSocket<TcpStream>) -> Option<String> {
    match socket.recv().await.unwrap() {
        Some(Message::Text(text)) => Some(text),
        None => None,
        other => panic!("{other:?}"),
    }
}

async fn expect_ok(mut stream: TcpStream) {
    let mut status = [0; 12];
    stream.read_exact(&mut status).await.unwrap();
    assert_eq!(&status, b"HTTP/1.1 200");
    let mut buf = [0; 512];
    while stream.read(&mut buf).await.unwrap() != 0 {}
}

#[test]
fn service_trial() {
    let site = Site::new();
    let quota = ritsu::io::TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let mut server = site.start_with_quota(
        &[
            "--max-paste-bytes",
            "131072",
            "--max-pastes",
            "2",
            "--max-connections",
            "2",
            "--compact-ms",
            "50",
            "--drain-ms",
            "5000",
        ],
        Some(quota.local_addr().unwrap().port()),
    );
    let web = site.web();
    let url = server.url(true, "/pastes/report");
    let metrics = server.url(true, "/metrics");
    let tmp = site.data().join("tmp");
    run(async {
        let base = loop {
            let page = send(&web, Method::Get, &metrics, "").await.body;
            if metric(&page, "demo_janitor_starts_total") > 0 {
                break page;
            }
            sleep(Duration::from_millis(10)).await;
        };
        let data = "x".repeat(131072);
        assert_eq!(
            send(&web, Method::Put, &url, data.clone()).await.status,
            201
        );
        assert_eq!(
            send(&web, Method::Put, &url, vec![0; 131073]).await.status,
            413
        );
        let small = server.url(true, "/pastes/small");
        assert_eq!(send(&web, Method::Put, &small, "ok").await.status, 201);
        let full = server.url(true, "/pastes/extra");
        assert_eq!(send(&web, Method::Put, &full, "more").await.status, 507);

        // Stall the first body, not the handshake. Only a new GET can succeed.
        let accept = || async {
            let (mut stream, _) = quota.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                assert!(head.len() < 4096);
                let mut byte = [0];
                stream.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
            }
            assert!(head.starts_with(b"GET /kv/quota HTTP/1.1\r\n"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n")
                .await
                .unwrap();
            stream
        };
        let upstream = async {
            let _stalled = accept().await;
            accept().await.write_all(b"500000").await.unwrap();
        };
        let summary = server.url(true, "/summary.json");
        let (answer, ()) = ritsu::join!(send(&web, Method::Get, &summary, ""), upstream);
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.headers.get_str("content-type"),
            Some("application/json")
        );
        assert_eq!(
            answer.body,
            r#"{"count":2,"upper_median_bytes":131072,"quota_bytes":500000}"#
        );
        let invalid = async { accept().await.write_all(b"broken").await.unwrap() };
        let (answer, ()) = ritsu::join!(send(&web, Method::Get, &summary, ""), invalid);
        assert_eq!(answer.status, 502);
        assert_eq!(send(&web, Method::Delete, &small, "").await.status, 204);

        let mut a = join(&server, "ann").await;
        assert_eq!(text(&mut a).await.unwrap(), "here 1 ann");
        let mut b = join(&server, "bob").await;
        for socket in [&mut a, &mut b] {
            assert_eq!(text(socket).await.unwrap(), "here 2 ann bob");
        }
        a.send("ready").await.unwrap();
        for socket in [&mut a, &mut b] {
            assert_eq!(text(socket).await.unwrap(), "msg 1 ann ready");
        }
        // Both plain slots are occupied. The backlog must drain when one frees up.
        let mut queued = TcpStream::connect(server.http).await.unwrap();
        queued
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        assert!(timeout(Duration::from_millis(100), queued.read(&mut [0]))
            .await
            .is_err());
        b.close(CloseCode::NORMAL).await.unwrap();
        expect_ok(queued).await;
        a.close(CloseCode::NORMAL).await.unwrap();

        let partial = || async {
            let mut stream = TcpStream::connect(server.http).await.unwrap();
            let request = b"PUT /pastes/report HTTP/1.1\r\nHost: localhost\r\n\
                            Content-Length: 6\r\nConnection: close\r\n\r\nabc";
            stream.write_all(request).await.unwrap();
            while !std::fs::read_dir(&tmp)
                .unwrap()
                .any(|file| file.unwrap().metadata().unwrap().len() == 3)
            {
                sleep(Duration::from_millis(10)).await;
            }
            stream
        };
        let slow = partial().await;
        assert_eq!(send(&web, Method::Get, &url, "").await.body, data);
        drop(slow);
        loop {
            let page = send(&web, Method::Get, &metrics, "").await.body;
            if metric(&page, "demo_connections") == 1
                && metric(&page, "demo_active_requests") == 1
                && metric(&page, "demo_chat_members") == 0
                && metric(&page, "demo_compactions_total") > 0
                && metric(&page, "ritsu_tasks") <= metric(&base, "ritsu_tasks")
                && metric(&page, "process_open_fds") <= metric(&base, "process_open_fds")
                && std::fs::read_dir(&tmp).unwrap().count() == 0
            {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(send(&web, Method::Get, &url, "").await.body, data);
        let mut last = partial().await;
        server.signal("-TERM");
        while !read(&server.log).contains("\"message\":\"stopping\"") {
            sleep(Duration::from_millis(10)).await;
        }
        last.write_all(b"def").await.unwrap();
        expect_ok(last).await;
    });
    assert!(
        server.wait(Duration::from_secs(10)).success(),
        "{}",
        read(&server.log)
    );
    assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0);
    let pastes = site.data().join("pastes");
    assert_eq!(std::fs::read_dir(&pastes).unwrap().count(), 1);
    assert_eq!(read(&pastes.join("report")), "abcdef");
}

#[test]
fn pastes_over_both_listeners() {
    let site = Site::new();
    let server = site.start(&["--max-paste-bytes", "1000", "--max-pastes", "3"]);
    let web = site.web();
    run(async {
        let plain = server.url(false, "/pastes/a");
        let secure = server.url(true, "/pastes/a");
        let first = send(&web, Method::Put, &plain, "one").await;
        assert_eq!((first.status, &*first.body), (201, "a\n"));
        let second = send(&web, Method::Put, &secure, "two").await;
        assert_eq!(second.status, 200);
        let answer = send(&web, Method::Get, &plain, "").await;
        assert_eq!((answer.status, &*answer.body), (200, "two"));
        assert_eq!(answer.headers.get("etag"), second.headers.get("etag"));
        assert_ne!(answer.headers.get("etag"), first.headers.get("etag"));
        let tag = [("If-None-Match", answer.headers.get("etag").unwrap())];
        let tag = Headers::from_pairs(tag).unwrap();
        let cached = send_with(&web, Method::Get, &plain, tag, "").await;
        assert_eq!(cached.status, 304);

        let posted = send(&web, Method::Post, &server.url(false, "/pastes"), "new").await;
        assert_eq!(posted.status, 201);
        let place = posted.headers.get_str("location").unwrap();
        let answer = send(&web, Method::Get, &server.url(true, place), "").await;
        assert_eq!(answer.body, "new");

        // Exactly the limit fits, however the length is announced.
        for (len, status) in [(1000, 201), (1001, 413)] {
            let url = server.url(false, &format!("/pastes/size{len}"));
            let known = send(&web, Method::Put, &url, vec![b'x'; len]).await;
            assert_eq!(known.status, status);
            let chunks = unfold(len, |left| async move {
                let n = left.min(100);
                (n > 0).then(|| (Ok(vec![b'x'; n]), left - n))
            });
            let chunked = send(&web, Method::Put, &url, Body::stream(None, chunks)).await;
            assert_eq!(chunked.status, if status == 201 { 200 } else { 413 });
        }
        let full = send(&web, Method::Put, &server.url(false, "/pastes/b"), "").await;
        assert_eq!(full.status, 507);

        let list = send(&web, Method::Get, &server.url(false, "/pastes"), "").await;
        assert_eq!(list.body.lines().count(), 3);
        assert_eq!(send(&web, Method::Delete, &plain, "").await.status, 204);
        assert_eq!(send(&web, Method::Delete, &plain, "").await.status, 404);
        assert_eq!(send(&web, Method::Get, &plain, "").await.status, 404);
        let wrong = send(&web, Method::Post, &plain, "").await;
        assert_eq!(wrong.status, 405);
        let allow = wrong.headers.get_str("allow");
        assert_eq!(allow, Some("GET, HEAD, PUT, DELETE"));
    });
}

#[test]
fn pastes_may_exceed_the_default_body_limit_of_the_library() {
    let site = Site::new();
    let server = site.start(&[]);
    let web = site.web();
    run(async {
        let url = server.url(false, "/pastes/large");
        let stored = send(&web, Method::Put, &url, vec![b'x'; 3 << 20]).await;
        assert_eq!(stored.status, 201);
    });
}

#[test]
fn hostile_requests_are_refused() {
    let site = Site::new();
    let server = site.start(&[]);
    std::fs::write(site.root.join("secret"), "secret").unwrap();
    let host = server.http;
    run(async {
        for path in [
            "/pastes/../../secret",
            "/pastes/..%2f..%2fsecret",
            "/pastes/%2e%2e/secret",
            "/pastes/..\\..\\secret",
            "/pastes//etc/passwd",
            "/pastes/.",
            "/pastes/",
            "/pastes/a%00",
        ] {
            let request =
                format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
            let answer = raw(&server, &request).await;
            assert!(answer.starts_with("HTTP/1.1 400"), "{path}: {answer}");
        }
        // Another spelling of a route is another route, except for a whole URI.
        for (path, status) in [
            ("/metrics", "200"),
            (&*format!("http://{host}/metrics"), "200"),
            (&*format!("http://{host}/pastes/../../secret"), "400"),
            ("http://evil.example/metrics", "400"),
            ("//metrics", "404"),
            ("/./metrics", "404"),
            ("/a/../metrics", "404"),
            ("/%6detrics", "404"),
        ] {
            let request =
                format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
            let answer = raw(&server, &request).await;
            assert_eq!(answer.get(9..12), Some(status), "{path}: {answer}");
        }
        // Each hides a second request that must never be answered.
        let hidden = format!("GET /healthz HTTP/1.1\r\nHost: {host}\r\n\r\n");
        for fields in [
            "Content-Length: 5\r\nTransfer-Encoding: chunked\r\n",
            "Content-Length: 5\r\nContent-Length: 6\r\n",
            "Content-Length: +5\r\n",
            "Content-Length : 5\r\n",
            "Transfer-Encoding: chunked, identity\r\n",
            "Transfer-Encoding: xchunked\r\n",
            "Transfer-Encoding:\u{b}chunked\r\n",
            "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n",
        ] {
            let head = format!("PUT /pastes/smuggled HTTP/1.1\r\nHost: {host}\r\n{fields}\r\n");
            let answer = raw(&server, &format!("{head}0\r\n\r\n{hidden}")).await;
            let status = answer.get(9..12).unwrap_or("").to_owned();
            assert!(status == "400" || status == "501", "{fields}: {answer}");
            assert_eq!(answer.matches("HTTP/1.1").count(), 1, "{fields}: {answer}");
        }
        let web = site.web();
        let url = server.url(false, "/pastes/smuggled");
        assert_eq!(send(&web, Method::Get, &url, "").await.status, 404);

        // Pages of other sites, by name and by origin.
        let rebound = "GET / HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n";
        assert!(raw(&server, rebound).await.starts_with("HTTP/1.1 421"));
        for (origin, status) in [
            ("http://evil.example", 421),
            (&format!("http://{host}"), 201),
        ] {
            let origin = Headers::from_pairs([("Origin", origin)]).unwrap();
            let url = server.url(false, "/pastes");
            let answer = send_with(&web, Method::Post, &url, origin, "").await;
            assert_eq!(answer.status, status);
        }
        let stream = TcpStream::connect(host).await.unwrap();
        let request = ClientRequest::new(host.to_string(), "/chat?name=a");
        let request = request.origin("http://evil.example");
        let refused = ritsu_ws::connect(stream, &request, Config::default()).await;
        assert!(refused.is_err());
    });
}

#[test]
fn clients_are_limited() {
    let site = Site::new();
    let server = site.start(&["--rate", "1", "--burst", "3"]);
    let web = site.web();
    run(async {
        let url = server.url(false, "/healthz");
        let mut statuses = Vec::new();
        for _ in 0..8 {
            let answer = send(&web, Method::Get, &url, "").await;
            if answer.status == 429 {
                assert!(answer.headers.contains("retry-after"));
            }
            statuses.push(answer.status);
        }
        assert_eq!(statuses[..3], [200; 3]);
        assert!(statuses.contains(&429), "{statuses:?}");
        let start = Instant::now();
        while send(&web, Method::Get, &url, "").await.status != 200 {
            assert!(start.elapsed() < LIMIT);
            sleep(Duration::from_millis(200)).await;
        }
    });
}

#[test]
fn commands_get_literal_arguments_and_the_request_id() {
    let site = Site::new();
    let (script, seen, trap) = (
        site.root.join("hook.sh"),
        site.root.join("seen"),
        site.root.join("trap"),
    );
    // The first argument is code for a shell. Print arguments and environment.
    let text = "for a in \"$@\"; do echo \"$a\"; done >\"$0.out\"\nenv >>\"$0.out\"\nmv \"$0.out\" \"$(dirname \"$0\")/seen\"\n";
    std::fs::write(&script, text).unwrap();
    let code = format!("$(touch {0}); `touch {0}` ; touch {0}", trap.display());
    let script = script.to_str().unwrap();
    let args = [
        "--hook",
        "/bin/sh",
        "--hook-arg",
        script,
        "--hook-arg",
        &code,
    ];
    let server = site.start(&args);
    let web = site.web();
    let id = run(async {
        let answer = send(&web, Method::Put, &server.url(false, "/pastes/a"), "x").await;
        reaches(&web, &server, "demo_hooks_ok_total", 1).await;
        answer.headers.get_str("x-request-id").unwrap().to_owned()
    });
    let seen = read(&seen);
    let mut lines = seen.lines();
    assert_eq!(lines.next(), Some(&*code));
    assert!(lines.next().unwrap().ends_with("/data/pastes/a"));
    assert!(
        seen.contains("PASTE_NAME=a\n") && !seen.contains("HOME="),
        "{seen}"
    );
    assert!(!trap.exists());

    let mark = format!("\"request\":\"{id}\"");
    let start = Instant::now();
    loop {
        let log = read(&server.log);
        let lines: Vec<_> = log.lines().filter(|line| line.contains(&mark)).collect();
        if lines.len() == 2 {
            assert!(lines
                .iter()
                .any(|line| line.contains("\"message\":\"hook\"")));
            break;
        }
        assert!(start.elapsed() < LIMIT, "{log}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_hanging_command_is_killed_with_everything_it_started() {
    let site = Site::new();
    let (script, pids) = (site.root.join("hook.sh"), site.root.join("pid"));
    let text = "case $PASTE_NAME in\nbad) echo no such paste >&2; exit 4;;\nesac\nsleep 1000 &\necho $! >\"$0.tmp\"\nmv \"$0.tmp\" \"$(dirname \"$0\")/pid\"\nwait\n";
    std::fs::write(&script, text).unwrap();
    let server = site.start(&[
        "--hook",
        "/bin/sh",
        "--hook-arg",
        script.to_str().unwrap(),
        "--hook-timeout-ms",
        "2000",
    ]);
    let web = site.web();
    run(async {
        for name in ["bad", "hang"] {
            let url = server.url(false, &format!("/pastes/{name}"));
            assert_eq!(send(&web, Method::Put, &url, "x").await.status, 201);
        }
        reaches(&web, &server, "demo_hooks_failed_total", 1).await;
        reaches(&web, &server, "demo_hooks_killed_total", 1).await;
    });
    let start = Instant::now();
    while !read(&server.log).contains("\"stderr\":\"no such paste\"") {
        assert!(start.elapsed() < LIMIT, "{}", read(&server.log));
        std::thread::sleep(Duration::from_millis(10));
    }
    // A signal of zero only asks whether the process exists.
    let pid = read(&pids).trim().to_owned();
    let alive = || {
        let mut kill = std::process::Command::new("kill");
        kill.args(["-0", &pid]).stderr(std::process::Stdio::null());
        kill.status().unwrap().success()
    };
    while alive() {
        assert!(start.elapsed() < LIMIT, "descendant {pid} survived");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn old_pastes_expire() {
    let site = Site::new();
    let server = site.start(&["--ttl-seconds", "1", "--compact-ms", "50"]);
    let web = site.web();
    run(async {
        let url = server.url(false, "/pastes/a");
        assert_eq!(send(&web, Method::Put, &url, "x").await.status, 201);
        reaches(&web, &server, "demo_expired_total", 1).await;
        assert_eq!(send(&web, Method::Get, &url, "").await.status, 404);
    });
}

#[cfg(feature = "unstable-h2")]
#[test]
fn websocket_upgrades_on_the_mixed_tls_listener_and_drains() {
    use ritsu_tls::{rustls::pki_types::ServerName, Connector};
    use std::sync::Arc;

    let site = Site::new();
    let mut server = site.start(&[]);
    run(async {
        let mut tls = site.tls();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let tcp = TcpStream::connect(server.https).await.unwrap();
        let io = Connector::new(Arc::new(tls))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        assert_eq!(io.alpn_protocol(), Some(b"http/1.1".as_slice()));
        let host = format!("localhost:{}", server.https.port());
        let request = ClientRequest::new(host, "/chat?name=secure");
        let mut ws = ritsu_ws::connect(io, &request, Config::default())
            .await
            .unwrap();
        ws.send("hello").await.unwrap();
        loop {
            match ws.recv().await.unwrap() {
                Some(Message::Text(text)) if text == "msg 1 secure hello" => break,
                Some(Message::Text(text)) if text.starts_with("here ") => (),
                other => panic!("unexpected chat message: {other:?}"),
            }
        }
        server.signal("-TERM");
        assert_eq!(ws.recv().await.unwrap(), None);
    });
    assert!(server.wait(LIMIT).success());
}

#[test]
fn presence_and_binary_messages() {
    let site = Site::new();
    let server = site.start(&[]);
    run(async {
        let mut a = join(&server, "ann").await;
        assert_eq!(text(&mut a).await.unwrap(), "here 1 ann");
        let mut b = join(&server, "bob").await;
        assert_eq!(text(&mut b).await.unwrap(), "here 2 ann bob");
        assert_eq!(text(&mut a).await.unwrap(), "here 2 ann bob");
        a.send("hello there").await.unwrap();
        for socket in [&mut a, &mut b] {
            assert_eq!(text(socket).await.unwrap(), "msg 1 ann hello there");
        }
        b.send(&[1u8, 2][..]).await.unwrap();
        assert_eq!(text(&mut b).await, None);
        assert_eq!(b.peer_close().unwrap().code(), CloseCode::UNSUPPORTED);
        assert_eq!(text(&mut a).await.unwrap(), "here 1 ann");
        a.close(CloseCode::NORMAL).await.unwrap();
    });
}

#[test]
fn a_client_that_does_not_read_is_disconnected() {
    let site = Site::new();
    let server = site.start(&["--rate", "0"]);
    let web = site.web();
    run(async {
        let mut deaf = join(&server, "deaf").await;
        // The WebSocket upgrade can finish before the room subscribes this client.
        assert_eq!(text(&mut deaf).await.unwrap(), "here 1 deaf");
        let mut fast = join(&server, "fast").await;
        let long = "x".repeat(4000);
        // More than the buffers of both sockets hold. The author is never
        // affected.
        let sent = 3000u64;
        // Several messages share a round trip. On a loaded machine, single ones
        // could take longer than the send timeout that the last part tests.
        const BATCH: u64 = 8;
        for batch in 0..sent / BATCH {
            for _ in 0..BATCH {
                fast.send(long.as_str()).await.unwrap();
            }
            for n in batch * BATCH + 1..=(batch + 1) * BATCH {
                loop {
                    let line = text(&mut fast).await.unwrap();
                    assert!(!line.starts_with("lagged"));
                    if line.starts_with("msg") {
                        assert!(line.starts_with(&format!("msg {n} fast xxx")));
                        break;
                    }
                }
            }
        }
        // Everything the deaf client gets is in order and gaps are announced.
        let (mut last, mut skipped, mut lags) = (0, 0, 0);
        while last < sent {
            let Some(line) = text(&mut deaf).await else {
                // TCP can accept more writes before we drain it. If that lets the
                // room see a fourth gap, it must evict rather than announce it.
                let close = deaf.peer_close().expect("slow reader needs a policy close");
                assert_eq!(close.code(), CloseCode::POLICY);
                assert_eq!(close.reason(), "too slow");
                assert_eq!(lags, 3);
                break;
            };
            let mut words = line.split(' ');
            let kind = words.next().unwrap();
            let n = words.next().unwrap().parse::<u64>().unwrap();
            match kind {
                "lagged" => (skipped, lags) = (skipped + n, lags + 1),
                "msg" => {
                    assert_eq!(n, last + 1 + skipped);
                    (last, skipped) = (n, 0);
                }
                _ => {}
            }
        }
        assert!(lags > 0);
        // If it is still connected, it stops reading again, now for good.
        loop {
            for _ in 0..100 {
                fast.send(long.as_str()).await.unwrap();
                while !text(&mut fast).await.unwrap().starts_with("msg") {}
            }
            let page = send(&web, Method::Get, &server.url(false, "/metrics"), "").await;
            if metric(&page.body, "demo_chat_members") == 1 {
                assert_eq!(metric(&page.body, "demo_chat_evicted_total"), 1);
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    });
}

/// A body that waits for its middle.
fn paused(pause: Duration) -> Body {
    Body::stream(
        Some(20),
        unfold(0, move |n| async move {
            if n == 1 {
                sleep(pause).await;
            }
            (n < 2).then(|| (Ok(vec![b'x'; 10]), n + 1))
        }),
    )
}

#[test]
fn a_running_upload_survives_the_signal() {
    let site = Site::new();
    let mut server = site.start(&[]);
    let web = site.web();
    let answer = run(async {
        let url = server.url(true, "/pastes/last");
        let upload = send(&web, Method::Put, &url, paused(Duration::from_millis(1500)));
        let stop = async {
            let other = site.web();
            reaches(&other, &server, "demo_active_requests", 2).await;
            server.signal("-TERM");
        };
        ritsu::join!(upload, stop).0
    });
    assert_eq!(answer.status, 201);
    assert_eq!(server.wait(LIMIT).code(), Some(0), "{}", read(&server.log));
    assert_eq!(read(&site.data().join("pastes/last")), "x".repeat(20));
}

#[test]
fn the_deadline_and_a_second_signal_end_a_stuck_upload() {
    for second in [false, true] {
        let site = Site::new();
        let mut server = site.start(&["--drain-ms", if second { "50000" } else { "1000" }]);
        let web = site.web();
        let start = run(async {
            let url = server.url(false, "/pastes/never");
            let upload = web.request(Method::Put, &url, Headers::new(), paused(LIMIT * 2));
            let stop = async {
                let other = site.web();
                reaches(&other, &server, "demo_active_requests", 2).await;
                let start = Instant::now();
                server.signal("-TERM");
                if second {
                    while !read(&server.log).contains("\"stopping\"") {
                        sleep(Duration::from_millis(10)).await;
                    }
                    server.signal("-INT");
                }
                start
            };
            let (result, start) = ritsu::join!(upload, stop);
            assert!(result.is_err());
            start
        });
        let code = server.wait(Duration::from_secs(20)).code();
        assert_eq!(code, Some(if second { 130 } else { 3 }));
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(!site.data().join("pastes/never").exists());
    }
}

/// How long one shutdown took, seen from outside and by its parts.
struct Shutdown {
    /// From before the signal is sent until the exit is seen.
    whole: Duration,
    /// Until the service has the signal.
    before: Duration,
    /// From the signal until the listeners, the service and the runtime ended.
    listeners: Duration,
    service: Duration,
    runtime: Duration,
    /// From then until the exit is seen.
    after: Duration,
}

impl Shutdown {
    fn new(whole: Duration, start: SystemTime, log: &str) -> Self {
        let line = log.lines().find(|l| l.starts_with("shutdown stages"));
        let line = line.unwrap_or_else(|| panic!("no times in {log}"));
        let at = |name: &str| {
            let word = line.split(' ').find_map(|w| w.strip_prefix(name));
            Duration::from_micros(word.expect(name).parse().unwrap())
        };
        let before = at("from=").saturating_sub(start.duration_since(UNIX_EPOCH).unwrap());
        let runtime = at("runtime=");
        Self {
            whole,
            before,
            listeners: at("listeners="),
            service: at("service="),
            runtime,
            after: whole.saturating_sub(before + runtime),
        }
    }
}

/// Stop the service while a request never lets go of a thread.
fn stop_beside_a_blocked_thread(what: &str, drain: Duration) -> Shutdown {
    let site = Site::new();
    let drain = drain.as_millis().to_string();
    let mut server = site.start(&[
        "--workers",
        "2",
        "--chaos-routes",
        "--chaos-times",
        "--drain-ms",
        &drain,
    ]);
    let web = site.web();
    let start = run(async {
        let mut stuck = TcpStream::connect(server.http).await.unwrap();
        let request = format!("GET /chaos/{what} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        stuck.write_all(request.as_bytes()).await.unwrap();
        // The probe has a connection of its own, which can land on the blocked
        // worker. Try another one then.
        loop {
            let probe = timeout(
                Duration::from_millis(300),
                reaches(&web, &server, "demo_active_requests", 2),
            );
            if probe.await.is_ok() {
                break;
            }
        }
        let start = (Instant::now(), SystemTime::now());
        server.signal("-TERM");
        // Keep the connection until the end.
        (start, stuck)
    });
    let status = server.wait(Duration::from_secs(30));
    let ((start, clock), _stuck) = start;
    let whole = start.elapsed();
    let log = read(&server.log);
    assert_eq!(status.code(), Some(3), "{log}");
    // Only a worker is named. The pool threads belong to the process.
    let named = log.contains("still running after shutdown: worker ");
    assert_eq!(named, what != "pool", "{log}");
    assert_eq!(log.contains(" in \"request\""), what != "pool", "{log}");
    Shutdown::new(whole, clock, &log)
}

/// Print how late single waits of this process end. The service inherits the
/// scheduling policy of this process, and macOS lets timers fire late depending
/// on it.
fn measure_waits() {
    let park = |wait: Duration| {
        let end = Instant::now() + wait;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            std::thread::park_timeout(left);
        }
    };
    let condvar = |wait: Duration| {
        let end = Instant::now() + wait;
        let (lock, changed) = (Mutex::new(()), Condvar::new());
        let mut held = lock.lock().unwrap();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            held = changed.wait_timeout(held, left).unwrap().0;
        }
    };
    let own = LocalExecutor::with_io_driver(IoDriver::Worker);
    let thread = LocalExecutor::with_io_driver(IoDriver::ReactorThread);
    let kinds: [(&str, &dyn Fn(Duration)); 4] = [
        ("ritsu worker driver", &|wait| own.run_until(sleep(wait))),
        ("ritsu timer thread", &|wait| thread.run_until(sleep(wait))),
        ("park_timeout", &park),
        ("Condvar::wait_timeout", &condvar),
    ];
    for wait in [10, 100, 500, 1000].map(Duration::from_millis) {
        let mut late = [const { Vec::new() }; 4];
        for _ in 0..10 {
            for (late, (_, run)) in late.iter_mut().zip(&kinds) {
                let start = Instant::now();
                run(wait);
                late.push(start.elapsed().saturating_sub(wait));
            }
        }
        for (late, (name, _)) in late.iter_mut().zip(&kinds) {
            println!("{name}, {wait:?}: late by {}", spread(late));
        }
    }
}

/// The least, the median and the most.
fn spread(times: &mut [Duration]) -> String {
    times.sort();
    let (first, last) = (times[0], times[times.len() - 1]);
    format!("{first:.1?} / {:.1?} / {last:.1?}", times[times.len() / 2])
}

// RITSU_DEMO_STUCK_RUNS repeats this. RITSU_DEMO_STUCK_MARGIN_MS makes it
// check the time as well, which needs an idle machine.
#[test]
fn a_blocked_thread_does_not_prevent_the_exit() {
    let env = |name: &str| std::env::var(name).ok().map(|text| text.parse().unwrap());
    let runs = env("RITSU_DEMO_STUCK_RUNS").unwrap_or(1);
    let margin = env("RITSU_DEMO_STUCK_MARGIN_MS").map(Duration::from_millis);
    let drain = Duration::from_millis(1000);
    // What the runtime adds for workers that do not stop.
    let limit = drain + ritsu_demo::server::STRAGGLERS;
    // A part of the drain time belongs to the listeners.
    let listeners = drain * 8 / 10;
    if runs > 1 {
        println!("least / median / most of each");
        measure_waits();
    }
    let mut missed = Vec::new();
    for what in ["poll", "drop", "pool"] {
        let all: Vec<_> = (0..runs)
            .map(|_| stop_beside_a_blocked_thread(what, drain))
            .collect();
        let part = |time: &dyn Fn(&Shutdown) -> Duration| {
            spread(&mut all.iter().map(time).collect::<Vec<_>>())
        };
        let over = |run: &Shutdown| run.whole.saturating_sub(limit);
        println!("{what}: {runs} runs, over the deadline by {}", part(&over));
        println!("  signal received after {}", part(&|run| run.before));
        let late = |run: &Shutdown| run.listeners.saturating_sub(listeners);
        println!("  listeners over their deadline by {}", part(&late));
        let rest = |run: &Shutdown| run.service - run.listeners;
        println!("  then the service took {}", part(&rest));
        let late = |run: &Shutdown| run.runtime.saturating_sub(limit);
        println!("  runtime over the deadline by {}", part(&late));
        println!("  exit seen after {}", part(&|run| run.after));
        let worst = all.iter().map(over).max().unwrap();
        if margin.is_some_and(|margin| worst > margin) {
            missed.push(format!("{what} by {worst:?}"));
        }
    }
    // After all of them, so that one run reports everything.
    assert!(missed.is_empty(), "over the deadline: {missed:?}");
}

#[test]
fn one_process_owns_the_directory() {
    let site = Site::new();
    let _server = site.start(&[]);
    let mut second = std::process::Command::new(env!("CARGO_BIN_EXE_ritsu-demo"));
    second.args(["--http", "127.0.0.1:0", "--data"]);
    let output = second.arg(site.data()).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("in use"));
}

#[test]
fn failures_before_a_request_are_logged_and_counted() {
    let site = Site::new();
    let server = site.start(&[]);
    let web = site.web();
    run(async {
        assert!(raw(&server, "GET\r\n\r\n")
            .await
            .starts_with("HTTP/1.1 400"));
        // Plain HTTP on the TLS port.
        let mut stream = TcpStream::connect(server.https).await.unwrap();
        let peer = stream.local_addr().unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        reaches(&web, &server, "demo_bad_heads_total", 1).await;
        reaches(&web, &server, "demo_handshakes_failed_total", 1).await;
        // The log has its own task, and the two connections end in any order.
        let line = format!("\"message\":\"handshake failed\",\"peer\":\"{peer}\"");
        for text in [&*line, "InvalidRequestLine"] {
            while !read(&server.log).contains(text) {
                sleep(Duration::from_millis(20)).await;
            }
        }
    });
}
