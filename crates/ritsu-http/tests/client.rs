//! Client connections and the pool, over scripted streams and real sockets.
mod common;
use common::{within, Output, Script, Step};
use ritsu::{
    io::{AsyncRead, AsyncWrite, TcpListener},
    sync::CancellationToken,
    time::timeout,
    Runtime,
};
use ritsu_http::Phase;
use ritsu_http::{
    proto::{Headers, Method, ParseError, Status},
    serve, Body, Client, ClientConfig, ClientConnection, Connect, ConnectionConfig, Error,
    Exchange, Origin, Response, ServeConfig, TcpConnector,
};
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

#[test]
fn application_timeouts_keep_the_label_and_do_not_match_protocol_phases() {
    let named = Error::Timeout(Phase::Application("connect"));
    assert!(matches!(
        named,
        Error::Timeout(Phase::Application("connect"))
    ));
    assert!(!matches!(named, Error::Timeout(Phase::Connect)));
    assert_eq!(named.to_string(), "timed out: connect");

    let elapsed = Error::from(ritsu::time::Elapsed);
    assert!(matches!(
        elapsed,
        Error::Timeout(Phase::Application("application"))
    ));
}

fn host() -> Headers {
    let mut headers = Headers::new();
    headers.append("Host", "a").unwrap();
    headers
}

fn connection(script: Script) -> ClientConnection<Script> {
    ClientConnection::new(script, ConnectionConfig::default())
}

const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

#[test]
fn one_connection_carries_responses_of_every_framing() {
    let (script, output) = Script::new([
        Step::Data(OK.into()),
        Step::After(
            "/2",
            b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\n".to_vec(),
        ),
        Step::After(
            "/3",
            b"HTTP/1.1 100 \r\n\r\nHTTP/1.1 103 \r\nLink: x\r\n\r\nHTTP/1.1 204 \r\n\r\n".to_vec(),
        ),
        Step::After(
            "/4",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\nT: 1\r\n\r\n"
                .to_vec(),
        ),
        Step::After("/5", b"HTTP/1.1 200 OK\r\n\r\nuntil close".to_vec()),
    ]);
    within(async {
        let mut c = connection(script);
        let headers = host();
        c.send(&Method::Get, "/1", &headers, b"").await.unwrap();
        // The previous body must be consumed first.
        assert!(!c.is_reusable());
        let early = c.send(&Method::Get, "/x", &headers, b"").await;
        assert!(matches!(early, Err(Error::InvalidState(_))));
        assert_eq!(c.read_to_end(2).await.unwrap(), b"ok");
        c.send(&Method::Head, "/2", &headers, b"").await.unwrap();
        assert_eq!(c.read_to_end(0).await.unwrap(), b"");
        let head = c.send(&Method::Post, "/3", &headers, b"").await.unwrap();
        assert_eq!(head.status, Status::NO_CONTENT);
        c.send(&Method::Put, "/4", &headers, b"up").await.unwrap();
        assert_eq!(c.read_to_end(9).await.unwrap(), b"abc");
        assert_eq!(c.trailers().unwrap().get_str("t"), Some("1"));
        c.send(&Method::Get, "/5", &headers, b"").await.unwrap();
        assert_eq!(c.read_to_end(99).await.unwrap(), b"until close");
        assert!(!c.is_reusable());
    });
    assert_eq!(
        output.text(),
        "GET /1 HTTP/1.1\r\nHost: a\r\n\r\nHEAD /2 HTTP/1.1\r\nHost: a\r\n\r\n\
         POST /3 HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\n\r\n\
         PUT /4 HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\nup\
         GET /5 HTTP/1.1\r\nHost: a\r\n\r\n"
    );
}

#[test]
fn idle_probe_refuses_eof_or_repeated_interruptions_without_writing() {
    for interruptions in [0, 1, 2, 3, 1000] {
        let (script, output) = Script::new(
            [Step::Data(OK.into())]
                .into_iter()
                .chain(std::iter::repeat_with(|| Step::Interrupt).take(interruptions)),
        );
        within(async {
            let mut c = connection(script);
            c.send(&Method::Get, "/first", &host(), b"").await.unwrap();
            assert_eq!(c.read_to_end(2).await.unwrap(), b"ok");
            assert!(c.is_reusable());
            let reads = output.reads();
            let writes = output.writes();
            let result = c.send(&Method::Get, "/never", &host(), b"").await;
            assert_eq!(output.writes(), writes, "wrote to a closed connection");
            assert!(matches!(result, Err(Error::InvalidState(_))));
            assert!(!c.is_reusable());
            assert_eq!(output.reads() - reads, (1 + interruptions).min(2));
        });
    }
}

#[test]
fn unusable_connections_are_recognized() {
    let send = |text: &str| {
        within(async {
            let mut c = connection(Script::text(text).0);
            let result = c.send(&Method::Get, "/", &host(), b"").await;
            let body = match &result {
                Ok(_) => Some(c.read_to_end(8).await),
                Err(_) => None,
            };
            (result, body, c.is_reusable())
        })
    };
    assert!(send(OK).2);
    // Extra bytes could pose as the next response.
    assert!(!send(&format!("{OK}HTTP/1.1 200 OK\r\n")).2);
    assert!(!send(&OK.replace("\r\n\r\n", "\r\nConnection: close\r\n\r\n")).2);
    assert!(!send(&OK.replace("HTTP/1.1", "HTTP/1.0")).2);
    let (_, body, reusable) = send(&OK.replace(": 2", ": 3"));
    assert!(matches!(body, Some(Err(Error::UnexpectedEof))) && !reusable);
    let (_, body, reusable) = send(&OK.replace(": 2", ": 9"));
    assert!(matches!(body, Some(Err(Error::BodyTooLarge))) && !reusable);
    assert!(matches!(send("").0, Err(Error::UnexpectedEof)));
    let both = OK.replace(": 2", ": 2\r\nTransfer-Encoding: chunked");
    assert!(matches!(
        send(&both).0,
        Err(Error::Parse(ParseError::AmbiguousLength))
    ));
    let switch = "HTTP/1.1 101 \r\n\r\n";
    assert!(matches!(send(switch).0, Err(Error::UnexpectedInterim)));
    let endless = "HTTP/1.1 100 \r\n\r\n".repeat(17);
    assert!(matches!(send(&endless).0, Err(Error::UnexpectedInterim)));
}

#[test]
fn invalid_requests_send_nothing_and_keep_the_connection() {
    let (script, output) = Script::text(OK);
    within(async {
        let mut c = connection(script);
        let missing = Headers::new();
        assert!(c.send(&Method::Get, "/", &missing, b"").await.is_err());
        assert!(c.send(&Method::Get, "/ x", &host(), b"").await.is_err());
        assert!(c.send(&Method::Connect, "a:1", &host(), b"").await.is_err());
        let mut managed = host();
        managed.append("Transfer-Encoding", "chunked").unwrap();
        assert!(c.send(&Method::Get, "/", &managed, b"").await.is_err());
        assert_eq!(output.text(), "");
        c.send(&Method::Get, "/", &host(), b"").await.unwrap();
    });
}

#[test]
fn timeouts_and_cancellation_retire_the_connection() {
    let short = Duration::from_millis(10);
    let mut config = ConnectionConfig::default();
    config.response_timeout = short;
    config.body_timeout = short;
    config.write_stall_timeout = short;
    within(async {
        let mut c = ClientConnection::new(Script::new([Step::Stall]).0, config.clone());
        let result = c.send(&Method::Get, "/", &host(), b"").await;
        assert!(matches!(result, Err(Error::Timeout(_))) && !c.is_reusable());

        let partial = Script::new([Step::Data(OK.trim_end_matches('k').into()), Step::Stall]);
        let mut c = ClientConnection::new(partial.0, config.clone());
        c.send(&Method::Get, "/", &host(), b"").await.unwrap();
        assert!(matches!(c.read_to_end(9).await, Err(Error::Timeout(_))));
        assert!(!c.is_reusable());

        let mut blocked = Script::new([Step::Stall]).0;
        blocked.write_size = 0;
        let mut c = ClientConnection::new(blocked, config);
        let result = c.send(&Method::Get, "/", &host(), b"").await;
        assert!(matches!(result, Err(Error::Timeout(_))) && !c.is_reusable());

        let mut c = connection(Script::new([Step::Stall]).0);
        let headers = host();
        let sending = c.send(&Method::Get, "/", &headers, b"");
        assert!(ritsu::time::timeout(short, sending).await.is_err());
        assert!(!c.is_reusable());
    });
}

#[test]
fn a_failed_send_leaves_no_earlier_response() {
    let first =
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\nT: 1\r\n\r\n";
    let mut config = ConnectionConfig::default();
    config.response_timeout = Duration::from_millis(10);
    within(async {
        let (script, _) = Script::new([Step::Data(first.into()), Step::Stall]);
        let mut c = ClientConnection::new(script, config);
        c.send(&Method::Get, "/", &host(), b"").await.unwrap();
        assert_eq!(c.read_to_end(9).await.unwrap(), b"abc");
        assert!(c.trailers().is_some());
        assert!(c.send(&Method::Get, "/", &host(), b"").await.is_err());
        assert!(c.read_to_end(9).await.is_err());
        assert!(c.trailers().is_none());
        assert!(c.finish_request().await.is_err());
    });
}

#[test]
fn a_body_is_not_complete_behind_bytes_lost_to_a_failed_call() {
    let start = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n";
    let end = "3\r\ndef\r\n0\r\n\r\n";
    let mut config = ConnectionConfig::default();
    config.body_timeout = Duration::from_millis(10);
    within(async {
        for limit in [2, 9] {
            let (near, mut far) = common::pipe(1000);
            let mut c = ClientConnection::new(near, config.clone());
            far.write(start.as_bytes()).await.unwrap();
            c.send(&Method::Get, "/", &host(), b"").await.unwrap();
            // Too long for the first limit, too slow for the second.
            assert!(c.read_to_end(limit).await.is_err());
            far.write(end.as_bytes()).await.unwrap();
            let rest = c.read_to_end(9).await;
            assert!(rest.is_err(), "{limit}: {rest:?}");
        }
        // A length beyond the limit fails before any byte, so nothing is lost.
        let mut c = connection(Script::text(OK).0);
        c.send(&Method::Get, "/", &host(), b"").await.unwrap();
        assert!(matches!(c.read_to_end(1).await, Err(Error::BodyTooLarge)));
        assert_eq!(c.read_to_end(2).await.unwrap(), b"ok");
    });
}

/// Hands out scripts in order and records where they went.
#[derive(Clone, Default)]
struct Scripts(Arc<Mutex<ScriptState>>);
#[derive(Default)]
struct ScriptState {
    ready: VecDeque<(Script, Output)>,
    opened: Vec<(String, Output)>,
}
impl Connect for Scripts {
    type Stream = Script;
    async fn connect(&self, origin: &Origin) -> io::Result<Script> {
        let mut state = self.0.lock().unwrap();
        let (script, output) = state
            .ready
            .pop_front()
            .ok_or(io::ErrorKind::ConnectionRefused)?;
        state.opened.push((origin.authority(), output));
        Ok(script)
    }
}
impl Scripts {
    fn client(
        scripts: impl IntoIterator<Item = Vec<Step>>,
        config: ClientConfig,
    ) -> (Client<Self>, Self) {
        let scripts_ = Self::default();
        let ready = scripts.into_iter().map(Script::new).collect();
        scripts_.0.lock().unwrap().ready = ready;
        (Client::new(scripts_.clone(), config), scripts_)
    }
    fn opened(&self) -> Vec<(String, String)> {
        let state = self.0.lock().unwrap();
        let text = |(host, output): &(String, Output)| (host.clone(), output.text());
        state.opened.iter().map(text).collect()
    }
}

async fn fetch(client: &Client<Scripts>, method: Method, url: &str) -> Result<Vec<u8>, Error> {
    let mut response = client
        .request(method, url, Headers::new(), Vec::new())
        .await?;
    response.read_to_end(1024).await
}

#[test]
fn pooled_response_exposes_the_head_before_the_trailers() {
    within(async {
        let reply =
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\n0\r\nT: done\r\n\r\n";
        let (client, _) =
            Scripts::client([vec![Step::Data(reply.into())]], ClientConfig::default());
        let mut response = client
            .request(
                Method::Get,
                "http://a/base/path",
                Headers::new(),
                ritsu_http::Body::empty(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.url().join("../next?q").unwrap().target(),
            "/next?q"
        );
        assert_eq!(response.head().status, Status::OK);
        assert_eq!(
            response.head().headers.get_only("transfer-encoding"),
            Some("chunked")
        );
        assert!(response.trailers().is_none());
        assert_eq!(response.read_to_end(1).await.unwrap(), b"x");
        assert_eq!(response.trailers().unwrap().get_only("t"), Some("done"));
    });
}

#[test]
fn response_debug_shows_only_the_status() {
    within(async {
        let reply = "HTTP/1.1 200 private\r\nX-Key: secret\r\nContent-Length: 4\r\n\r\nbody";
        let (client, _) =
            Scripts::client([vec![Step::Data(reply.into())]], ClientConfig::default());
        let response = client.get("http://a/?token=secret").await.unwrap();
        assert_eq!(format!("{response:?}"), "ClientResponse { status: 200 }");
        client.get("http://b/").await.unwrap_err();
    });
}

#[test]
fn the_pool_reuses_only_finished_connections_of_the_same_origin() {
    let twice = || {
        vec![
            Step::Data(OK.into()),
            Step::After("/2", OK.into()),
            Step::Stall,
        ]
    };
    let config = ClientConfig::default();
    let (client, scripts) = Scripts::client([twice(), twice(), twice(), twice()], config);
    within(async {
        fetch(&client, Method::Get, "http://a/1").await.unwrap();
        assert_eq!(client.idle_connections(), 1);
        fetch(&client, Method::Get, "http://A:80/2").await.unwrap();
        assert_eq!(scripts.opened().len(), 1);
        // Another host, port or scheme never shares it.
        for url in ["http://b/1", "http://a:81/1", "https://a/1"] {
            fetch(&client, Method::Get, url).await.unwrap();
        }
        assert_eq!((scripts.opened().len(), client.idle_connections()), (4, 4));
        // An abandoned body closes the connection.
        drop(client.get("http://b/2").await.unwrap());
        assert_eq!(client.idle_connections(), 3);
        client.close_idle();
        assert_eq!(client.idle_connections(), 0);
    });
}

#[test]
fn authority_reaches_connector_and_host_together() {
    for (raw, expected) in [
        ("EXAMPLE.:00080", "example."),
        ("A:", "a"),
        ("A%2EB:00081", "a%2eb:81"),
        ("[::AB]", "[::ab]"),
        ("[::1]:0065535", "[::1]:65535"),
    ] {
        let (client, scripts) =
            Scripts::client([vec![Step::Data(OK.into())]], ClientConfig::default());
        within(fetch(&client, Method::Get, &format!("http://{raw}/"))).unwrap();
        let opened = scripts.opened();
        assert_eq!(opened[0].0, expected);
        assert!(opened[0].1.contains(&format!("\r\nHost: {expected}\r\n")));
    }
    for raw in ["u@a", "a:0", "a:65536", "[::1", "a:+80"] {
        assert!(ritsu_http::Url::parse(&format!("http://{raw}/")).is_err());
    }
}

#[test]
fn short_writes_preserve_the_permitted_head_and_coalesced_body() {
    let expected = concat!(
        "POST /path?q=1 HTTP/1.1\r\n",
        "X-Test: first\r\nx-test: second\r\nHost: [::ab]:10001\r\n",
        "Content-Length: 4\r\n\r\nbody"
    );
    within(async {
        for size in 1..=expected.len() {
            let (client, scripts) = Scripts::client(
                [vec![Step::After("body", OK.into())]],
                ClientConfig::default(),
            );
            scripts.0.lock().unwrap().ready[0].0.write_size = size;
            let fields =
                Headers::from_pairs([("X-Test", " first "), ("x-test", "second")]).unwrap();
            client
                .request(
                    Method::Post,
                    "http://[::AB]:10001/path?q=1",
                    fields,
                    b"body".to_vec(),
                )
                .await
                .unwrap();
            assert_eq!(scripts.opened()[0].1, expected, "write limit {size}");
        }
    });
}

#[test]
fn the_last_client_releases_idle_streams() {
    let (client, scripts) = Scripts::client([reusable()], ClientConfig::default());
    let other = client.clone();
    within(fetch(&client, Method::Get, "http://a/")).unwrap();
    drop(client);
    assert_eq!(other.idle_connections(), 1);
    let state = scripts.0.lock().unwrap();
    assert!(!state.opened[0].1.sole_owner());
    drop(other);
    assert!(state.opened[0].1.sole_owner());
}

#[test]
fn no_replay_after_a_stream_write() {
    let reused = vec![Step::Data(OK.into()), Step::ResetAfter("payload")];
    let (client, scripts) = Scripts::client(
        [reused, vec![Step::Data(OK.into())]],
        ClientConfig::default(),
    );
    within(async {
        fetch(&client, Method::Get, "http://a/1").await.unwrap();
        let body = Body::stream(Some(7), ritsu::stream::iter([Ok(b"payload".to_vec())]));
        let result = client
            .request(Method::Put, "http://a/2", Headers::new(), body)
            .await;
        assert!(matches!(result, Err(Error::Io(_))));
    });
    let opened = scripts.opened();
    assert_eq!(opened.len(), 1);
    assert!(opened[0].1.ends_with("payload"));
}

#[test]
fn retry_spends_the_only_fresh_attempt() {
    let reused = vec![Step::Data(OK.into()), Step::After("/2", Vec::new())];
    let (client, scripts) = Scripts::client(
        [reused, vec![], vec![Step::Data(OK.into())]],
        ClientConfig::default(),
    );
    within(async {
        fetch(&client, Method::Get, "http://a/1").await.unwrap();
        assert!(matches!(
            client.get("http://a/2").await,
            Err(Error::UnexpectedEof)
        ));
    });
    assert_eq!(scripts.opened().len(), 2);
    assert_eq!(client.open_connections(), 0);
}

#[test]
fn only_unanswered_idempotent_requests_on_reused_connections_repeat() {
    // The first connection closes on its second request, after some reply.
    let closing = |reply: &str| {
        vec![
            Step::Data(OK.into()),
            Step::After(
                "/2",
                if reply.is_empty() {
                    Vec::new()
                } else {
                    reply.into()
                },
            ),
        ]
    };
    let run = |method: Method, reply: &str| {
        let scripts = [closing(reply), vec![Step::Data(OK.into())]];
        let (client, scripts) = Scripts::client(scripts, ClientConfig::default());
        within(async {
            fetch(&client, Method::Get, "http://a/1").await.unwrap();
            let result = fetch(&client, method, "http://a/2").await;
            (result, scripts.opened().len())
        })
    };
    let (result, opened) = run(Method::Get, "");
    assert_eq!((result.unwrap(), opened), (b"ok".to_vec(), 2));
    assert_eq!(run(Method::Delete, "").1, 2);
    for (method, reply) in [
        (Method::Post, ""),
        (Method::Patch, ""),
        (Method::Get, "H"),
        (Method::Get, "HTTP/1.1 100 \r\n\r\n"),
    ] {
        let (result, opened) = run(method, reply);
        assert!(matches!(result, Err(Error::UnexpectedEof)));
        assert_eq!(opened, 1);
    }
    // A reset counts as closed.
    let reset = vec![Step::Data(OK.into()), Step::ResetAfter("/2")];
    let scripts = [reset, vec![Step::Data(OK.into())]];
    let (client, scripts) = Scripts::client(scripts, ClientConfig::default());
    within(async {
        fetch(&client, Method::Get, "http://a/1").await.unwrap();
        fetch(&client, Method::Get, "http://a/2").await.unwrap();
    });
    assert_eq!(scripts.opened().len(), 2);
    // A streamed body cannot be produced again, whatever the method.
    let scripts = [closing(""), vec![Step::Data(OK.into())]];
    let (client, scripts) = Scripts::client(scripts, ClientConfig::default());
    within(async {
        fetch(&client, Method::Get, "http://a/1").await.unwrap();
        let body = Body::stream(None, ritsu::stream::iter([Ok(b"x".to_vec())]));
        let sending = client.request(Method::Put, "http://a/2", Headers::new(), body);
        assert!(matches!(sending.await, Err(Error::UnexpectedEof)));
    });
    assert_eq!(scripts.opened().len(), 1);
    // A new connection that closes is not repeated.
    let (client, scripts) = Scripts::client(
        [vec![], vec![Step::Data(OK.into())]],
        ClientConfig::default(),
    );
    let result = within(fetch(&client, Method::Get, "http://a/"));
    assert!(matches!(result, Err(Error::UnexpectedEof)));
    assert_eq!(scripts.opened().len(), 1);
}

#[test]
fn system_model_pool() {
    // The path decides what the first socket delivers. Each checkout is one request.
    const TARGETS: [&str; 3] = ["/1", "/2", "/3"];
    let unsolicited = || OK.replace("ok", "no").into_bytes();
    for path in include_str!("../../../scripts/models/Pool.trace")
        .trim()
        .split("\n\n")
    {
        let mut first = vec![Step::Data(OK.into())];
        let half_closed = path.contains("HalfClose");
        let mut asked = 0;
        let mut answers = Vec::new();
        let mut discarded = false;
        for line in path.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [op, phase, result, uploaded] = fields[..] else {
                panic!("{line}")
            };
            match op {
                "Checkout" => asked += 1,
                "Interrupt" => first.push(Step::Interrupt),
                "Inject" if phase == "Upload" => {
                    first.push(Step::After(TARGETS[asked], unsolicited()));
                }
                "Inject" => first.push(Step::Data(unsolicited())),
                // The answer that the unsolicited one displaced.
                "Displace" => first.push(Step::Data(OK.into())),
                "HalfClose" => first.push(Step::After(
                    TARGETS[asked],
                    b"HTTP/1.1 200 OK\r\n\r\nok".to_vec(),
                )),
                "Finish" => {
                    assert_eq!(uploaded, "TRUE");
                    if result != "3" && !half_closed {
                        first.push(Step::After(TARGETS[asked], OK.into()));
                    }
                    answers.push(if result == "3" { b"no" } else { b"ok" });
                }
                "Stray" | "End" | "Exhaust" => {
                    assert_eq!(phase, "Discard");
                    discarded = true;
                    answers.push(b"ok");
                }
                "Borrow" | "Reuse" => (),
                _ => panic!("{line}"),
            }
        }
        let (client, scripts) = Scripts::client(
            [first, vec![Step::Data(OK.into())]],
            ClientConfig::default(),
        );
        within(async {
            fetch(&client, Method::Get, "http://a/1").await.unwrap();
            assert_eq!(client.idle_connections(), 1);
            if half_closed {
                // The response ends at EOF before the request body is ready.
                let (tx, rx) = ritsu::channel::bounded(1);
                let body = Body::stream(None, ritsu::stream::from_receiver(rx));
                let mut c = client
                    .request(Method::Post, "http://a/2", Headers::new(), body)
                    .await
                    .unwrap();
                assert_eq!(c.read_to_end(2).await.unwrap(), b"ok");
                tx.send(Ok(b"late".to_vec())).await.unwrap();
                drop(tx);
                c.finish_request().await.unwrap();
                assert!(scripts.opened()[0].1.ends_with("4\r\nlate\r\n0\r\n\r\n"));
                return;
            }
            for (target, answer) in TARGETS[1..].iter().zip(&answers) {
                let url = format!("http://a{target}");
                assert_eq!(
                    fetch(&client, Method::Post, &url).await.unwrap(),
                    *answer,
                    "{path}"
                );
            }
        });
        assert_eq!(answers.len(), asked);
        assert_eq!(scripts.opened().len(), 1 + usize::from(discarded), "{path}");
    }
}

#[test]
fn a_connection_closed_while_idle_is_replaced_even_for_post() {
    for end in [
        vec![],
        vec![Step::Interrupt],
        vec![Step::Interrupt, Step::Interrupt],
        std::iter::repeat_with(|| Step::Interrupt)
            .take(1000)
            .collect(),
        vec![Step::Reset],
        vec![Step::Data(b"HTTP/1.1 200".to_vec())],
    ] {
        let mut first = vec![Step::Data(OK.into())];
        first.extend(end);
        let scripts = [first, vec![Step::Data(OK.into())]];
        let (client, scripts) = Scripts::client(scripts, ClientConfig::default());
        within(async {
            fetch(&client, Method::Get, "http://a/1").await.unwrap();
            fetch(&client, Method::Post, "http://a/2").await.unwrap();
        });
        let opened = scripts.opened();
        assert_eq!(opened.len(), 2);
        assert!(!opened[0].1.contains("/2"));
    }
}

#[test]
fn idle_limits_and_expiry_hold() {
    let one = || vec![Step::Data(OK.into()), Step::Stall];
    let mut config = ClientConfig::default();
    config.max_idle_per_origin = 2;
    config.max_idle = 3;
    let (client, _) = Scripts::client((0..6).map(|_| one()), config);
    within(async {
        let mut held = Vec::new();
        for url in [
            "http://a/",
            "http://a/",
            "http://a/",
            "http://b/",
            "http://b/",
        ] {
            let mut response = client.get(url).await.unwrap();
            response.read_to_end(9).await.unwrap();
            held.push(response);
        }
        held.truncate(3);
        assert_eq!(client.idle_connections(), 2);
        drop(held);
        assert_eq!(client.idle_connections(), 3);
    });
    for config in [
        {
            let mut config = ClientConfig::default();
            config.idle_timeout = Duration::ZERO;
            config
        },
        {
            let mut config = ClientConfig::default();
            config.max_idle_per_origin = 0;
            config
        },
    ] {
        let (client, scripts) = Scripts::client([one(), one()], config);
        within(async {
            fetch(&client, Method::Get, "http://a/").await.unwrap();
            assert_eq!(client.idle_connections(), 0);
            fetch(&client, Method::Get, "http://a/").await.unwrap();
        });
        assert_eq!(scripts.opened().len(), 2);
    }
}

fn redirect(code: u16, location: &str) -> Vec<Step> {
    let text = format!("HTTP/1.1 {code} \r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n");
    vec![Step::Data(text.into()), Step::Stall]
}

#[test]
fn redirects_are_opt_in_and_shed_credentials_across_origins() {
    let mut headers = Headers::new();
    for (name, value) in [
        ("Authorization", "secret"),
        ("Cookie", "secret"),
        ("aUtHoRiZaTiOn", "secret"),
        ("X-Api-Key", "secret"),
        ("Accept", "text/plain"),
        ("PrOxY-aUtHoRiZaTiOn", "secret"),
        ("COoKie", "secret"),
        ("Accept", "text/html"),
        ("Content-Type", "text/plain"),
    ] {
        headers.append(name, value).unwrap();
    }
    let run = |start: &str, method: Method, body: &str, limit, hops: Vec<Vec<Step>>| {
        let mut config = ClientConfig::default();
        config.max_redirects = limit;
        let hops = hops.into_iter().chain([vec![Step::Data(OK.into())]]);
        let (client, scripts) = Scripts::client(hops, config);
        let response = within(client.request(method, start, headers.clone(), body));
        let response = response.unwrap();
        (
            response.head().status.code(),
            response.url().to_string(),
            scripts.opened(),
        )
    };
    let (code, url, opened) = run("http://a/", Method::Get, "", 0, vec![redirect(302, "/x")]);
    assert_eq!((code, &*url, opened.len()), (302, "http://a/", 1));

    let (code, url, opened) = run(
        "http://a/",
        Method::Get,
        "",
        1,
        vec![redirect(302, "http://b/x")],
    );
    assert_eq!((code, &*url), (200, "http://b/x"));
    assert!(opened[0].1.contains("secret"));
    assert!(!opened[1].1.contains("secret") && opened[1].1.contains("Accept: text/plain"));
    assert!(opened[1].1.contains("Host: b\r\n"));
    let (_, _, opened) = run(
        "http://a/",
        Method::Post,
        "payload",
        1,
        vec![redirect(303, "http://b/")],
    );
    let sent = &opened[1].1;
    assert!(sent.starts_with("GET /") && sent.ends_with("\r\n\r\n"));
    assert!(!sent.contains("secret") && !sent.contains("Content-Type"));
    assert!(sent.contains("Accept: text/plain\r\nAccept: text/html\r\n"));

    // Network references inherit only the scheme. A fragment is never authority.
    let hops = [
        "//[ABCD::1]:080/x#//b",
        "?q=//b",
        "HtTpS://[abcd::1]:80/",
        "//[ABCD::1]/",
    ]
    .map(|location| {
        let text = format!("HTTP/1.1 302 \r\nLocation: {location}\r\nConnection: close\r\n\r\n");
        vec![Step::Data(text.into())]
    });
    let (_, url, opened) = run("http://[abcd::1]/", Method::Get, "", 4, hops.into());
    assert_eq!(url, "https://[abcd::1]/");
    assert_eq!(opened.len(), 5);
    assert!(opened[2].1.starts_with("GET /x?q=//b "));
    for (i, (_, text)) in opened.iter().enumerate() {
        assert_eq!(text.matches("secret").count(), if i < 3 { 6 } else { 0 });
        assert!(text
            .lines()
            .filter(|line| line.starts_with("Accept:"))
            .eq(["Accept: text/plain", "Accept: text/html"]));
    }

    // A different port is another origin.
    let hops = vec![redirect(302, "http://a:81/"), redirect(302, "http://a:82/")];
    let (_, _, opened) = run("http://a/", Method::Get, "", 5, hops);
    assert!(opened[1..].iter().all(|(_, text)| !text.contains("secret")));

    // Close each connection so the return to A uses a fresh scripted reply.
    let hops = ["http://b/", "http://A:80/back", "/last"].map(|location| {
        let text = format!("HTTP/1.1 302 \r\nLocation: {location}\r\nConnection: close\r\n\r\n");
        vec![Step::Data(text.into())]
    });
    let (_, url, opened) = run("http://a/", Method::Get, "", 3, hops.into());
    assert_eq!(url, "http://a/last");
    assert_eq!(opened.len(), 4);
    assert_eq!(opened[0].1.matches("secret").count(), 6);
    for (_, text) in &opened[1..] {
        assert!(!text.contains("secret"));
        assert!(text
            .contains("Accept: text/plain\r\nAccept: text/html\r\nContent-Type: text/plain\r\n"));
    }

    // The same origin keeps fields. The idle connection has no more replies,
    // so these start with a server that closes.
    let close = |code: u16| {
        let text = format!("HTTP/1.1 {code} \r\nLocation: y\r\nConnection: close\r\n\r\n");
        vec![Step::Data(text.into())]
    };
    let (_, url, opened) = run("http://a/x/", Method::Post, "data", 1, vec![close(307)]);
    assert_eq!(url, "http://a/x/y");
    assert!(opened[1].1.starts_with("POST /x/y ") && opened[1].1.ends_with("\r\n\r\ndata"));
    assert!(opened[1].1.contains("Authorization: secret"));
    let (_, _, opened) = run("http://a/x/", Method::Post, "data", 1, vec![close(303)]);
    assert!(opened[1].1.starts_with("GET /x/y ") && opened[1].1.ends_with("\r\n\r\n"));
    assert!(!opened[1].1.contains("Content-"));

    let mut config = ClientConfig::default();
    config.max_redirects = 1;
    let (client, _) = Scripts::client([close(307), vec![Step::Data(OK.into())]], config);
    let body = Body::stream(None, ritsu::stream::iter([Ok(b"x".to_vec())]));
    let response = within(client.request(Method::Post, "http://a/", Headers::new(), body));
    assert_eq!(response.unwrap().head().status.code(), 307);

    // Returned instead of followed.
    for (start, method, body, hop) in [
        ("https://a/", Method::Get, "", redirect(302, "http://a/")),
        ("http://a/", Method::Put, "data", redirect(307, "http://b/")),
        ("http://a/", Method::Get, "", redirect(302, "http://u:p@b/")),
        (
            "http://a/",
            Method::Get,
            "",
            redirect(302, "file:///etc/passwd"),
        ),
        ("http://a/", Method::Get, "", redirect(304, "/x")),
    ] {
        let (code, _, opened) = run(start, method, body, 5, vec![hop]);
        assert!(code >= 300 && opened.len() == 1, "{start} {code}");
    }
}

#[test]
fn urls_and_hosts_are_checked_before_connecting() {
    let (client, scripts) = Scripts::client([vec![]], ClientConfig::default());
    within(async {
        assert!(client.get("http://a/ b").await.is_err());
        let result = client.request(Method::Get, "http://a/", host(), Vec::new());
        assert!(matches!(result.await, Err(Error::Header(_))));
        assert_eq!(scripts.opened().len(), 0);
        let tcp = Client::new(TcpConnector::new(), ClientConfig::default());
        for url in ["https://127.0.0.1/", "http://example.com/"] {
            let Err(Error::Io(error)) = tcp.get(url).await else {
                panic!("{url}");
            };
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        }
    });
}

#[test]
fn client_and_server_agree_over_tcp() {
    async fn echo(mut exchange: Exchange<ritsu::io::TcpStream>) -> Result<(), Error> {
        if exchange.request().path() == "/early" {
            // Refuse without reading a body too large to drain.
            return exchange
                .respond(Response::text(Status::CONTENT_TOO_LARGE, "no"))
                .await;
        }
        let body = exchange.read_to_end(1 << 20).await?;
        exchange.start(Status::OK, Headers::new(), None).await?;
        for piece in body.chunks(10_000) {
            exchange.write(piece).await?;
        }
        Ok(())
    }
    let runtime = Runtime::new(2, 32).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = CancellationToken::new();
    // Long enough that a busy machine never closes before the client reads.
    let mut config = ServeConfig::default();
    config.connection.drain_timeout = Duration::from_secs(25);
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), echo);
    server.spawn(serving).ok().unwrap();
    let client = Client::new(TcpConnector::new(), ClientConfig::default());
    let mut group = runtime.group();
    for n in 0..4u8 {
        let client = client.clone();
        let requests = async move {
            for size in [0, 1, 9_000, 300_000] {
                let body: Vec<u8> = (0..size).map(|i| (i % 251) as u8 ^ n).collect();
                let url = format!("http://localhost:{port}/echo");
                let mut response = client
                    .request(Method::Post, &url, Headers::new(), body.clone())
                    .await
                    .unwrap();
                assert_eq!(response.head().status, Status::OK);
                assert!(response.read_to_end(1 << 20).await.unwrap() == body);
            }
        };
        group.spawn(requests).ok().unwrap();
    }
    within(async {
        for result in group.join_all().await {
            result.unwrap();
        }
        let idle = client.idle_connections();
        assert!((1..=4).contains(&idle), "{idle}");
        let url = format!("http://127.0.0.1:{port}/early");
        let body = vec![0; 100_000];
        let response = client
            .request(Method::Post, &url, Headers::new(), body)
            .await
            .unwrap();
        assert_eq!(response.head().status, Status::CONTENT_TOO_LARGE);
        drop(response);
        // The server waits for idle peers to close as well.
        client.close_idle();
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        let report = report.unwrap().unwrap();
        assert_eq!((report.failed, report.aborted), (0, 0));
        assert!(report.accepted <= 5);
    });
}

#[test]
fn bytes_sent_between_requests_never_answer_the_next_one() {
    use ritsu::coop::{checkpoint, DEFAULT_BUDGET};
    let evil = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nevil";
    // Budget spent by the application in the same poll as the check.
    for spent in [0, 1, DEFAULT_BUDGET - 2, DEFAULT_BUDGET - 1, DEFAULT_BUDGET] {
        let first = || vec![Step::Data(OK.into()), Step::Data(evil.into()), Step::Stall];
        within(async {
            let mut c = connection(Script::new(first()).0);
            c.send(&Method::Get, "/1", &host(), b"").await.unwrap();
            assert_eq!(c.read_to_end(9).await.unwrap(), b"ok");
            ritsu::coop::yield_now().await;
            for _ in 0..spent {
                checkpoint().await;
            }
            if spent == DEFAULT_BUDGET {
                // Negative control: an ordinary checkpoint really would defer here.
                assert!(poll(std::pin::pin!(checkpoint())).await.is_none());
            }
            let headers = host();
            let second = poll(std::pin::pin!(c.send(&Method::Get, "/2", &headers, b""))).await;
            assert!(
                matches!(second, Some(Err(Error::InvalidState(_)))),
                "{spent}"
            );
            assert!(!c.is_reusable());

            let scripts = [first(), vec![Step::Data(OK.into())]];
            let (client, scripts) = Scripts::client(scripts, ClientConfig::default());
            fetch(&client, Method::Get, "http://a/1").await.unwrap();
            ritsu::coop::yield_now().await;
            for _ in 0..spent {
                checkpoint().await;
            }
            let body = fetch(&client, Method::Post, "http://a/2").await.unwrap();
            assert_eq!(
                (body, scripts.opened().len()),
                (b"ok".to_vec(), 2),
                "{spent}"
            );
        });
    }
}

#[test]
fn a_body_that_spends_the_budget_does_not_hide_stray_bytes() {
    // Each step is one read, so the server decides how much budget is used.
    let run = |reads: usize, odd: bool| {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", reads * 100);
        let mut steps = vec![Step::Data(head.into())];
        steps.extend((0..reads).map(|_| Step::Data(vec![b'x'; 100])));
        steps.push(Step::Data(OK.replace("ok", "no").into()));
        steps.push(Step::Stall);
        let scripts = [steps, vec![Step::Data(OK.into())]];
        let (client, _) = Scripts::client(scripts, ClientConfig::default());
        within(async {
            let mut first = client.get("http://a/1").await.unwrap();
            first.read_to_end(1 << 20).await.unwrap();
            drop(first);
            // Reads cost an even number of units.
            if odd {
                ritsu::coop::checkpoint().await;
            }
            fetch(&client, Method::Get, "http://a/2").await.unwrap()
        })
    };
    for reads in 1..140 {
        for odd in [false, true] {
            assert_eq!(run(reads, odd), b"ok", "{reads}");
        }
    }
}

#[test]
fn ready_response_reads_yield_between_polls() {
    let count = 2 * ritsu::coop::DEFAULT_BUDGET as usize;
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {count}\r\n\r\n");
    let (script, output) = Script::new(
        [Step::Data(head.into())]
            .into_iter()
            .chain((0..count).map(|_| Step::Data(vec![b'x']))),
    );
    let mut config = ConnectionConfig::default();
    config.response_timeout = Duration::ZERO;
    config.body_timeout = Duration::ZERO;
    within(async {
        let mut client = ClientConnection::new(script, config);
        client.send(&Method::Get, "/", &host(), b"").await.unwrap();
        ritsu::coop::yield_now().await;
        let reads = output.reads();
        let mut body = std::pin::pin!(client.read_to_end(count));
        assert!(poll(body.as_mut()).await.is_none());
        assert!((1..=ritsu::coop::DEFAULT_BUDGET as usize).contains(&(output.reads() - reads)));
        ritsu::coop::yield_now().await;
        assert_eq!(body.await.unwrap(), vec![b'x'; count]);
    });
}

#[test]
fn ready_framing_cannot_outlive_the_response_deadline() {
    let head = format!(
        "HTTP/1.1 200 OK\r\nX: {}\r\nContent-Length: 0\r\n\r\n",
        "x".repeat(256)
    );
    let trailer = format!("0\r\nX: {}\r\n\r\n", "x".repeat(256));
    let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let mut config = ConnectionConfig::default();
    config.response_timeout = Duration::ZERO;
    config.body_timeout = Duration::ZERO;
    let split = |text: String| text.into_bytes().into_iter().map(|b| Step::Data(vec![b]));
    within(async {
        let budget = ritsu::coop::DEFAULT_BUDGET as usize;
        let (script, output) = Script::new(split(head));
        let mut client = ClientConnection::new(script, config.clone());
        let head = client.send(&Method::Get, "/", &host(), b"").await;
        assert!(
            matches!(head, Err(Error::Timeout(Phase::ResponseHead))),
            "{head:?}"
        );
        assert!((1..=budget).contains(&output.reads()));
        assert!(!client.is_reusable());

        let input = [Step::Data(chunked.into())]
            .into_iter()
            .chain(split(trailer));
        let (script, output) = Script::new(input);
        let mut client = ClientConnection::new(script, config);
        client.send(&Method::Get, "/", &host(), b"").await.unwrap();
        ritsu::coop::yield_now().await;
        let before = output.reads();
        let body = client.read(&mut [0]).await;
        assert!(matches!(body, Err(Error::Timeout(Phase::Body))), "{body:?}");
        assert_eq!(output.reads() - before, budget);
        assert!(!client.is_reusable());
    });
}

#[test]
fn framing_bytes_do_not_extend_the_body_timeout() {
    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX: ";
    let mut trailer = vec![b'x'; 200];
    trailer.extend_from_slice(b"\r\n\r\n");
    let script = Script::new([
        Step::Data(head.into()),
        Step::Drip(Duration::from_millis(5), trailer),
    ]);
    let mut config = ConnectionConfig::default();
    config.body_timeout = Duration::from_millis(200);
    within(async {
        let mut c = ClientConnection::new(script.0, config);
        c.send(&Method::Get, "/", &host(), b"").await.unwrap();
        assert!(matches!(c.read_to_end(9).await, Err(Error::Timeout(_))));
    });
}

/// Poll once, keeping the place of a waiting request.
async fn poll<F: std::future::Future>(mut future: std::pin::Pin<&mut F>) -> Option<F::Output> {
    std::future::poll_fn(|cx| {
        std::task::Poll::Ready(match future.as_mut().poll(cx) {
            std::task::Poll::Ready(output) => Some(output),
            std::task::Poll::Pending => None,
        })
    })
    .await
}

fn reusable() -> Vec<Step> {
    vec![Step::Data(OK.into()), Step::Stall]
}

#[test]
fn cancelled_and_timed_out_connects_return_both_places() {
    struct Pending;
    impl Connect for Pending {
        type Stream = Script;
        async fn connect(&self, _: &Origin) -> io::Result<Script> {
            std::future::pending().await
        }
    }
    let mut config = ClientConfig::default();
    config.max_connections = 1;
    config.max_connections_per_origin = 1;
    config.connect_timeout = Duration::from_millis(20);
    let client = Client::new(Pending, config);
    within(async {
        let mut first = Box::pin(client.get("http://a/"));
        assert!(poll(first.as_mut()).await.is_none());
        assert_eq!(client.open_connections(), 1);
        drop(first);
        assert_eq!(client.open_connections(), 0);
        assert!(matches!(
            client.get("http://a/").await,
            Err(Error::Timeout(Phase::Connect))
        ));
        assert_eq!(client.open_connections(), 0);
        let mut next = Box::pin(client.get("http://a/"));
        assert!(poll(next.as_mut()).await.is_none());
        assert_eq!(client.open_connections(), 1);
        drop(next);
        assert_eq!(client.open_connections(), 0);
    });
}

#[test]
fn zero_connection_limits_each_allow_one() {
    for (total, per_origin, next) in [(0, 2, "http://b/"), (2, 0, "http://a/")] {
        let mut config = ClientConfig::default();
        config.max_connections = total;
        config.max_connections_per_origin = per_origin;
        let (client, _) = Scripts::client([reusable(), reusable()], config);
        within(async {
            let held = client.get("http://a/").await.unwrap();
            let mut waiting = Box::pin(client.get(next));
            assert!(poll(waiting.as_mut()).await.is_none());
            assert_eq!(client.open_connections(), 1);
            drop(held);
            waiting.await.unwrap();
        });
    }
}

#[test]
fn requests_over_the_limit_wait_in_order() {
    let scripts = (0..9).map(|_| vec![Step::Data(OK.into())]);
    let mut config = ClientConfig::default();
    config.max_connections_per_origin = 1;
    config.max_connections = 2;
    let (client, scripts) = Scripts::client(scripts, config);
    within(async {
        let first = client.get("http://a/1").await.unwrap();
        let mut second = Box::pin(client.get("http://a/2"));
        let mut third = Box::pin(client.get("http://a/3"));
        let mut fourth = Box::pin(client.get("http://a/4"));
        assert!(poll(second.as_mut()).await.is_none());
        assert!(poll(third.as_mut()).await.is_none());
        assert!(poll(fourth.as_mut()).await.is_none());
        // Another origin is not held up by the line for this one.
        let other = client.get("http://b/1").await.unwrap();
        assert_eq!(client.open_connections(), 2);
        let mut last = Box::pin(client.get("http://c/1"));
        assert!(poll(last.as_mut()).await.is_none());
        drop(other);
        drop(last.await.unwrap());

        drop(first);
        // The place already belongs to the second request.
        assert!(poll(third.as_mut()).await.is_none());
        drop(second);
        // Its cancellation passes the place on, still in order.
        assert!(poll(fourth.as_mut()).await.is_none());
        drop(third.await.unwrap());
        drop(fourth.await.unwrap());
        assert_eq!(client.open_connections(), 0);
        let texts: Vec<_> = scripts.opened().into_iter().map(|(_, text)| text).collect();
        assert_eq!(texts.len(), 5);
        for (text, path) in texts.iter().zip(["/1", "/1", "/1", "/3", "/4"]) {
            assert!(text.starts_with(&format!("GET {path} ")), "{texts:?}");
        }
    });
}

/// As documented at `Client`. The others are not stuck forever, because their wait has a limit.
#[test]
fn a_request_that_is_only_kept_can_hold_a_place() {
    let mut config = ClientConfig::default();
    config.max_connections = 1;
    config.acquire_timeout = Duration::from_millis(50);
    let (client, _) = Scripts::client([reusable()], config);
    within(async {
        let first = client.get("http://a/").await.unwrap();
        let mut kept = Box::pin(client.get("http://a/"));
        assert!(poll(kept.as_mut()).await.is_none());
        drop(first);
        // The place is free, but it belongs to the one that is not polled.
        let result = client.get("http://a/").await;
        assert!(matches!(
            result,
            Err(Error::Timeout(Phase::ConnectionLimit))
        ));
        drop(kept);
        let result = client.get("http://a/").await;
        assert!(!matches!(result, Err(Error::Timeout(_))));
    });
}

#[test]
fn an_idle_connection_makes_room_for_another_origin() {
    let mut config = ClientConfig::default();
    config.max_connections = 2;
    let (client, scripts) = Scripts::client((0..4).map(|_| reusable()), config);
    within(async {
        for host in ["a", "b", "c", "d"] {
            let url = format!("http://{host}/");
            fetch(&client, Method::Get, &url).await.unwrap();
            assert!(client.open_connections() <= 2);
        }
        assert_eq!(
            (client.idle_connections(), client.open_connections()),
            (2, 2)
        );
        client.close_idle();
        assert_eq!(client.open_connections(), 0);
        assert_eq!(scripts.opened().len(), 4);
    });
}

#[test]
fn waiting_for_a_place_times_out_and_failures_return_places() {
    let mut config = ClientConfig::default();
    config.max_connections = 1;
    config.acquire_timeout = Duration::from_millis(50);
    // The first connection answers. Every later attempt is refused.
    let (client, _) = Scripts::client([reusable()], config);
    within(async {
        let held = client.get("http://a/").await.unwrap();
        let result = client.get("http://b/").await;
        assert!(matches!(
            result,
            Err(Error::Timeout(Phase::ConnectionLimit))
        ));
        drop(held);
        for _ in 0..3 {
            assert!(matches!(client.get("http://b/").await, Err(Error::Io(_))));
        }
        assert_eq!(client.open_connections(), 0);
    });
}

#[test]
fn limits_hold_under_concurrent_and_cancelled_requests() {
    async fn slow(mut exchange: Exchange<ritsu::io::TcpStream>) -> Result<(), Error> {
        ritsu::coop::yield_now().await;
        exchange.respond(Response::new(Status::OK).body("ok")).await
    }
    let runtime = Runtime::new(2, 64).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let config = ServeConfig::default();
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), slow);
    server.spawn(serving).ok().unwrap();
    let mut config = ClientConfig::default();
    config.max_connections_per_origin = 3;
    let client = Client::new(TcpConnector::new(), config);
    let mut group = runtime.group();
    for n in 0..16u64 {
        let (client, base) = (client.clone(), base.clone());
        let work = async move {
            for round in 0..20 {
                let request = client.get(&base);
                if (n + round) % 4 == 0 {
                    // Give up at an arbitrary point.
                    let limit = Duration::from_micros(n * 50);
                    let _ = ritsu::time::timeout(limit, request).await;
                } else {
                    let mut response = request.await.unwrap();
                    assert_eq!(response.read_to_end(9).await.unwrap(), b"ok");
                }
                assert!(client.open_connections() <= 3);
            }
        };
        group.spawn(work).ok().unwrap();
    }
    within(async {
        for result in group.join_all().await {
            result.unwrap();
        }
        assert_eq!(client.open_connections(), client.idle_connections());
        client.close_idle();
        assert_eq!(client.open_connections(), 0);
        stop.cancel();
        server.join_next().await.unwrap().1.unwrap().unwrap();
    });
}

#[test]
fn a_stream_that_reports_input_it_did_not_append_ends_the_request() {
    struct Claims(Script, bool);
    impl AsyncRead for Claims {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            self.0.read(dst).await
        }
        async fn read_append<'a>(&'a mut self, _: &'a mut Vec<u8>, _: usize) -> io::Result<usize> {
            Ok(usize::from(!std::mem::replace(&mut self.1, true)))
        }
    }
    impl AsyncWrite for Claims {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            self.0.write(src).await
        }
        async fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    within(async {
        let script = Script::new([Step::Stall]).0;
        let mut client = ClientConnection::new(Claims(script, false), ConnectionConfig::default());
        let headers = host();
        let send = client.send(&Method::Get, "/", &headers, b"");
        let error = timeout(Duration::from_secs(5), send)
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(&error, Error::Io(e) if e.kind() == io::ErrorKind::InvalidData),
            "{error:?}"
        );
    });
}
