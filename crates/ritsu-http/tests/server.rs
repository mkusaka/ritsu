//! Server connections over scripted streams, without sockets.
mod common;
use common::{within, Output, Script, Step};
use ritsu::sync::CancellationToken;
use ritsu_http::Phase;
use ritsu_http::{
    proto::{Headers, ParseError, Status},
    BodyRate, Error, Exchange, Response, ServerConfig, ServerConnection,
};
use std::{
    future::{pending, Future},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

fn config() -> ServerConfig {
    let mut config = ServerConfig::default();
    config.max_drain_bytes = 8;
    config.drain_timeout = Duration::from_millis(20);
    config
}

fn run<F: Future<Output = Result<(), Error>>>(
    (script, output): (Script, Output),
    config: ServerConfig,
    handler: impl Fn(Exchange<Script>) -> F,
) -> (String, Result<(), Error>) {
    let result = within(ServerConnection::new(script, config).run(&handler));
    (output.text(), result)
}

async fn echo(mut exchange: Exchange<Script>) -> Result<(), Error> {
    let body = exchange.read_to_end(1024).await?;
    let target = exchange.request().target.clone();
    let text = format!("{target}:{}", String::from_utf8(body).unwrap());
    exchange.respond(Response::new(Status::OK).body(text)).await
}

/// Answer without looking at the request body.
async fn ignore(mut exchange: Exchange<Script>) -> Result<(), Error> {
    exchange.respond(Response::new(Status::OK).body("ok")).await
}

fn ok(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}
fn last(body: &str) -> String {
    ok(body).replace("Content-Length", "Connection: close\r\nContent-Length")
}

#[test]
fn json_bytes_keeps_status_and_encoded_body() {
    let bytes = br#"{ "error": "timed out" }"#.to_vec();
    let original = bytes.as_ptr();
    let response = Response::json_bytes(Status::GATEWAY_TIMEOUT, bytes);
    assert_eq!(response.status, Status::GATEWAY_TIMEOUT);
    assert_eq!(
        response.headers.get_only("content-type"),
        Some("application/json")
    );
    assert_eq!(response.body, br#"{ "error": "timed out" }"#);
    assert_eq!(response.body.as_ptr(), original);
}

#[test]
fn pipelined_requests_answer_in_order_for_every_split() {
    let input = "GET /1 HTTP/1.1\r\nHost: a\r\n\r\n\
        POST /2 HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n\r\nabc\
        POST /3 HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nde\r\n0\r\n\r\n\
        GET /4 HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n\
        GET /never HTTP/1.1\r\nHost: a\r\n\r\n";
    let expected = ok("/1:") + &ok("/2:abc") + &ok("/3:de") + &last("/4:");
    for at in 1..input.len() {
        let (a, b) = input.split_at(at);
        let (mut script, output) = Script::new([Step::Data(a.into()), Step::Data(b.into())]);
        script.write_size = at;
        let (text, result) = run((script, output), config(), echo);
        assert_eq!(text, expected, "{at}");
        result.unwrap();
    }
}

#[test]
fn large_fixed_body_reads_keep_the_following_head() {
    const SIZE: usize = 256 * 1024;
    let head = format!("POST /upload HTTP/1.1\r\nHost: a\r\nContent-Length: {SIZE}\r\n\r\n");
    let tail = "GET /next HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";
    for collect in [false, true] {
        let mut wire = head.as_bytes().to_vec();
        wire.extend((0..SIZE).map(|i| i as u8));
        wire.extend_from_slice(tail.as_bytes());
        let (script, output) = Script::new([Step::Data(wire)]);
        within(
            ServerConnection::new(script, config()).run(&|mut x| async move {
                if x.request().target == "/upload" {
                    if collect {
                        let data = x.read_to_end(SIZE).await?;
                        assert_eq!(data.len(), SIZE);
                        assert!(data.iter().enumerate().all(|(i, &b)| b == i as u8));
                    } else {
                        let mut data = vec![0; SIZE + 1];
                        let mut at = 0;
                        loop {
                            let n = x.read(&mut data[at..]).await?;
                            if n == 0 {
                                break;
                            }
                            at += n;
                        }
                        assert_eq!(at, SIZE);
                        assert!(data[..at].iter().enumerate().all(|(i, &b)| b == i as u8));
                    }
                } else {
                    assert_eq!(x.request().target, "/next");
                }
                x.respond(Response::new(Status::OK).body("ok")).await
            }),
        )
        .unwrap();
        assert_eq!(output.text(), ok("ok") + &last("ok"));
        assert!(output.reads() < 20, "{}", output.reads());
    }
}

#[test]
fn an_empty_line_after_a_request_leaves_the_connection_idle() {
    let post = "POST /1 HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\n\r\nx";
    let get = "GET /2 HTTP/1.1\r\nHost: a\r\n\r\n";
    let mut limits = config();
    limits.header_timeout = Duration::from_millis(20);
    let pause = || Step::Pause(Duration::from_millis(200));
    // The empty line comes with the body or alone.
    for lines in [vec!["\r\n"], vec!["", "\r\n"]] {
        let mut steps = vec![Step::Data((post.to_owned() + lines[0]).into())];
        steps.extend(lines[1..].iter().map(|line| Step::Data((*line).into())));
        steps.extend([pause(), Step::Data(get.into())]);
        let (text, result) = run(Script::new(steps), limits.clone(), echo);
        assert_eq!(text, ok("/1:x") + &ok("/2:"), "{lines:?}");
        result.unwrap();
    }
    // Shutdown ends the wait as for any idle connection.
    let (script, output) =
        Script::new([Step::Data((post.to_owned() + "\r\n").into()), Step::Stall]);
    let token = CancellationToken::new();
    let connection = ServerConnection::new(script, config()).shutdown(token.clone());
    let stop = async {
        ritsu::time::sleep(Duration::from_millis(50)).await;
        token.cancel();
    };
    let serving = ritsu::time::timeout(Duration::from_secs(5), connection.run(&echo));
    let (result, ()) = within(ritsu::future::join(serving, stop));
    result.expect("shutdown was not noticed").unwrap();
    assert_eq!(output.text(), ok("/1:x"));
}

#[test]
fn a_raised_limit_does_not_hide_lost_bytes() {
    let handler = |mut exchange: Exchange<Script>| async move {
        exchange.limit_body(3);
        let (mut all, mut raised) = (Vec::new(), false);
        loop {
            let mut piece = [0; 2];
            match exchange.read(&mut piece).await {
                Ok(0) => break,
                Ok(n) => all.extend_from_slice(&piece[..n]),
                Err(Error::BodyTooLarge) if !raised => {
                    raised = true;
                    exchange.limit_body(9);
                }
                Err(error) => return Err(error),
            }
        }
        exchange.respond(Response::new(Status::OK).body(all)).await
    };
    let head = "POST / HTTP/1.1\r\nHost: a\r\n";
    let input = format!(
        "{head}Transfer-Encoding: chunked\r\n\r\n\
         2\r\nab\r\n2\r\ncd\r\n2\r\nef\r\n0\r\n\r\n"
    );
    let (text, result) = run(Script::text(&input), config(), handler);
    assert!(text.starts_with("HTTP/1.1 413 "), "{text}");
    assert!(matches!(result, Err(Error::BodyTooLarge)));
    // An announced length fails before any byte, so nothing is lost.
    let input = format!("{head}Content-Length: 6\r\n\r\nabcdef");
    let (text, result) = run(Script::text(&input), config(), handler);
    assert!(text.ends_with("\r\n\r\nabcdef"), "{text}");
    result.unwrap();
}

#[test]
fn failed_collection_cannot_return_the_suffix_or_trailers() {
    let handler = |mut exchange: Exchange<Script>| async move {
        let error = exchange.read_to_end(1).await.unwrap_err();
        assert!(matches!(error, Error::BodyTooLarge));
        assert!(exchange.read_to_end(32).await.is_err());
        assert!(exchange.read(&mut [0; 8]).await.is_err());
        assert!(exchange.read(&mut []).await.is_err());
        assert!(exchange.trailers().is_none());
        Err(error)
    };
    let (text, result) = run(
        Script::text(
            "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n\
                      2\r\nab\r\n2\r\ncd\r\n0\r\nX-Sum: 4\r\n\r\n",
        ),
        config(),
        handler,
    );
    assert!(text.starts_with("HTTP/1.1 413 "), "{text}");
    assert!(matches!(result, Err(Error::BodyTooLarge)));

    let (text, result) = run(
        Script::text("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\nab"),
        config(),
        |mut exchange| async move {
            assert!(matches!(
                exchange.read_to_end(1).await,
                Err(Error::BodyTooLarge)
            ));
            let body = exchange.read_to_end(2).await?;
            exchange.respond(Response::new(Status::OK).body(body)).await
        },
    );
    assert_eq!(text, last("ab"));
    result.unwrap();
}

#[test]
fn a_timed_out_read_stays_failed_when_the_body_becomes_available() {
    let mut limits = config();
    limits.body_timeout = Duration::ZERO;
    let input = Script::new([
        Step::Data("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 4\r\n\r\nab".into()),
        Step::After("200 OK", "cd".into()),
    ]);
    let (_, result) = run(input, limits, |mut exchange| async move {
        let error = exchange.read_to_end(8).await.unwrap_err();
        assert!(matches!(error, Error::Timeout(Phase::Body)));
        exchange.start(Status::OK, Headers::new(), Some(0)).await?;
        assert!(exchange.read(&mut [0; 8]).await.is_err());
        assert!(exchange.read_to_end(8).await.is_err());
        Err(error)
    });
    assert!(matches!(result, Err(Error::Timeout(Phase::Body))));
}

#[test]
fn direct_fixed_read_still_uses_the_body_deadline() {
    let mut limits = config();
    limits.body_timeout = Duration::ZERO;
    let input = Script::new([
        Step::Data("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 32768\r\n\r\nab".into()),
        Step::Stall,
    ]);
    let (_, result) = run(input, limits, |mut x| async move {
        let mut dst = vec![0; 16 * 1024];
        assert_eq!(x.read(&mut dst).await?, 2);
        assert_eq!(&dst[..2], b"ab");
        let error = x.read(&mut dst).await.unwrap_err();
        assert!(matches!(error, Error::Timeout(Phase::Body)));
        assert!(matches!(
            x.read(&mut dst).await,
            Err(Error::InvalidState(_))
        ));
        Err(error)
    });
    assert!(matches!(result, Err(Error::Timeout(Phase::Body))));
}

#[test]
fn ready_pipeline_wins_even_with_no_wait_budget() {
    let mut limits = config();
    limits.idle_timeout = Duration::ZERO;
    limits.header_timeout = Duration::ZERO;
    limits.body_total_timeout = Duration::ZERO;
    limits.body_timeout = Duration::ZERO;
    limits.drain_timeout = Duration::ZERO;
    let input = "POST /a HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\n\r\nxGET /b HTTP/1.1\r\nHost: a\r\n\r\n";
    let (text, result) = run(Script::text(input), limits, echo);
    result.unwrap();
    assert_eq!(text, ok("/a:x") + &ok("/b:"));
}

#[test]
fn ready_request_reads_yield_between_polls() {
    use std::{future::poll_fn, pin::pin, task::Poll};

    let count = 2 * ritsu::coop::DEFAULT_BUDGET as usize;
    let head = format!("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: {count}\r\n\r\n");
    let (script, output) = Script::new(
        [Step::Data(head.into())]
            .into_iter()
            .chain((0..count).map(|_| Step::Data(vec![b'x']))),
    );
    let mut limits = config();
    limits.max_body_bytes = Some(count as u64);
    let (_, result) = run((script, output.clone()), limits, |mut exchange| {
        let output = output.clone();
        async move {
            ritsu::coop::yield_now().await;
            let reads = output.reads();
            let mut body = pin!(exchange.read_to_end(count));
            assert!(poll_fn(|cx| Poll::Ready(body.as_mut().poll(cx).is_pending())).await);
            assert!((1..=ritsu::coop::DEFAULT_BUDGET as usize).contains(&(output.reads() - reads)));
            assert_eq!(body.await?, vec![b'x'; count]);
            Ok(())
        }
    });
    result.unwrap();
}

#[test]
fn exchange_drop_requires_a_clean_finish_before_another_handler() {
    let input = "GET / HTTP/1.1\r\nHost: a\r\n\r\n".repeat(2);
    for (length, panic, expected) in [(Some(2), false, 1), (None, true, 1), (None, false, 2)] {
        let calls = AtomicUsize::new(0);
        let (text, result) = run(Script::text(&input), config(), |mut exchange| {
            calls.fetch_add(1, Ordering::Relaxed);
            async move {
                exchange.start(Status::OK, Headers::new(), length).await?;
                exchange.write(b"x").await?;
                drop(exchange);
                assert!(!panic, "after settlement");
                Ok(())
            }
        });
        assert_eq!(calls.load(Ordering::Relaxed), expected);
        assert_eq!(text.matches("HTTP/1.1").count(), expected);
        assert_eq!(result.is_ok(), expected == 2);
        assert_eq!(
            text.matches("0\r\n\r\n").count(),
            if expected == 2 { 2 } else { 0 }
        );
        assert_eq!(matches!(result, Err(Error::HandlerPanicked)), panic);
    }
}

#[test]
fn unread_bodies_are_drained_or_close_the_connection() {
    let request = |n: usize| {
        let body = "x".repeat(n);
        format!("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: {n}\r\n\r\n{body}")
    };
    let next = "GET / HTTP/1.1\r\nHost: a\r\n\r\n";
    let (text, _) = run(Script::text(&(request(8) + next)), config(), ignore);
    assert_eq!(text, ok("ok").repeat(2));
    // Known to be too long, so the close is announced.
    let (text, _) = run(Script::text(&(request(9) + next)), config(), ignore);
    assert_eq!(text, last("ok"));
    // Discovered only while draining. Unread bytes never become a request.
    let chunked = "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n9\r\n123456789\r\n0\r\n\r\n";
    let (text, _) = run(Script::text(&(chunked.to_owned() + next)), config(), ignore);
    assert_eq!(text, ok("ok"));
    // The body never arrives.
    let (script, output) = Script::new([
        Step::Data(request(5).trim_end_matches('x').into()),
        Step::Stall,
    ]);
    let (text, result) = run((script, output), config(), ignore);
    assert_eq!(text, ok("ok"));
    result.unwrap();
}

#[test]
fn drain_at_the_limit_waits_for_the_last_trailer_at_every_split() {
    let prefix = "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n\
                  3\r\nabc\r\n5\r\ndefgh\r\n0\r\nX-End: yes\r\n";
    let next = "GET /next HTTP/1.1\r\nHost: a\r\n\r\n";
    for separator in ["\r\n", ""] {
        let input = format!("{prefix}{separator}{next}");
        for at in 1..input.len() {
            let (a, b) = input.split_at(at);
            let stream = Script::new([Step::Data(a.into()), Step::Data(b.into())]);
            let (text, result) = run(stream, config(), ignore);
            if separator.is_empty() {
                assert!(matches!(result, Err(Error::Parse(_))), "{at}");
                assert_eq!(text, ok("ok"));
            } else {
                result.unwrap();
                assert_eq!(text, ok("ok").repeat(2));
            }
        }
    }
}

#[test]
fn continue_is_sent_only_when_the_body_is_wanted() {
    let head = "POST /a HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n";
    let interim = "HTTP/1.1 100 Continue\r\n\r\n";
    let script = Script::new([
        Step::Data(head.into()),
        Step::After("100 Continue", b"hi".to_vec()),
    ]);
    assert_eq!(
        run(script, config(), echo).0,
        interim.to_owned() + &ok("/a:hi")
    );
    let pipelined = Script::new([
        Step::Data(format!("GET /first HTTP/1.1\r\nHost: a\r\n\r\n{head}").into_bytes()),
        Step::After("100 Continue", b"hi".to_vec()),
    ]);
    assert_eq!(
        run(pipelined, config(), echo).0,
        ok("/first:") + interim + &ok("/a:hi")
    );
    // The client did not wait.
    let eager = Script::text(&format!("{head}hi"));
    assert_eq!(run(eager, config(), echo).0, ok("/a:hi"));
    // A final response instead. Whether a body follows is unknown.
    let refused = Script::text(&format!("{head}GET / HTTP/1.1\r\nHost: a\r\n\r\n"));
    assert_eq!(run(refused, config(), ignore).0, last("ok"));
    // An oversized body is refused before asking for it.
    let huge = head.replace(": 2", ": 2000");
    let (text, result) = run(Script::text(&huge), config(), echo);
    assert!(text.starts_with("HTTP/1.1 413 ") && !text.contains("100 Continue"));
    assert!(matches!(result, Err(Error::BodyTooLarge)));
    // HTTP/1.0 has no interim responses.
    let old = Script::text(&(head.replace("HTTP/1.1", "HTTP/1.0") + "hi"));
    assert_eq!(run(old, config(), echo).0, last("/a:hi"));
    let other = Script::text(&head.replace("100-continue", "magic"));
    assert!(run(other, config(), echo).0.starts_with("HTTP/1.1 417 "));
    let empty = Script::text(&head.replace("100-continue", "magic").replace(": 2", ": 0"));
    assert_eq!(run(empty, config(), echo).0, ok("/a:"));
}

#[test]
fn bodiless_responses_keep_the_connection_in_step() {
    let handler = |mut exchange: Exchange<Script>| async move {
        match exchange.request().path() {
            "/204" => exchange.respond(Response::new(Status::NO_CONTENT)).await,
            "/304" => exchange.respond(Response::new(Status::NOT_MODIFIED)).await,
            "/205" => exchange.respond(Response::new(Status::RESET_CONTENT)).await,
            "/stream" => {
                exchange.start(Status::OK, Headers::new(), None).await?;
                exchange.write(b"hidden").await
            }
            _ => {
                exchange
                    .respond(Response::new(Status::OK).body("body"))
                    .await
            }
        }
    };
    let get = |method: &str, path: &str| format!("{method} {path} HTTP/1.1\r\nHost: a\r\n\r\n");
    let input = get("HEAD", "/")
        + &get("HEAD", "/stream")
        + &get("GET", "/204")
        + &get("GET", "/304")
        + &get("GET", "/205")
        + &get("GET", "/");
    let (text, result) = run(Script::text(&input), config(), handler);
    assert_eq!(
        text,
        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n\
         HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
         HTTP/1.1 204 No Content\r\n\r\n\
         HTTP/1.1 304 Not Modified\r\n\r\n\
         HTTP/1.1 205 Reset Content\r\nContent-Length: 0\r\n\r\n"
            .to_owned()
            + &ok("body")
    );
    result.unwrap();
}

#[test]
fn streaming_interleaves_reads_and_writes() {
    let handler = |mut exchange: Exchange<Script>| async move {
        exchange.start(Status::OK, Headers::new(), None).await?;
        let mut piece = [0; 4];
        loop {
            match exchange.read(&mut piece).await? {
                0 => break,
                n => exchange.write(&piece[..n]).await?,
            }
        }
        assert_eq!(exchange.trailers().unwrap().get_str("sum"), Some("7"));
        let mut trailers = Headers::new();
        trailers.append("Total", "7")?;
        exchange.finish_with_trailers(&trailers).await
    };
    let head = "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n";
    let script = Script::new([
        Step::Data(head.into()),
        // The client sends the rest only after the first echo.
        Step::After("abcd", b"3\r\nefg\r\n0\r\nSum: 7\r\n\r\n".to_vec()),
    ]);
    let (text, result) = run(script, config(), handler);
    result.unwrap();
    assert_eq!(
        text,
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
         4\r\nabcd\r\n3\r\nefg\r\n0\r\nTotal: 7\r\n\r\n"
    );
}

#[test]
fn old_clients_get_close_delimited_streams_and_optional_keep_alive() {
    let handler = |mut exchange: Exchange<Script>| async move {
        if exchange.request().path() == "/fixed" {
            return ignore(exchange).await;
        }
        exchange.start(Status::OK, Headers::new(), None).await?;
        exchange.write(b"plain").await
    };
    let input = "GET /fixed HTTP/1.0\r\nConnection: keep-alive\r\n\r\n\
        GET /stream HTTP/1.0\r\nConnection: keep-alive\r\n\r\nGET /fixed HTTP/1.0\r\n\r\n";
    let (text, _) = run(Script::text(input), config(), handler);
    assert_eq!(
        text,
        ok("ok").replace("Content-Length", "Connection: keep-alive\r\nContent-Length")
            + "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nplain"
    );
    let (text, _) = run(
        Script::text("GET /fixed HTTP/1.0\r\n\r\nGET"),
        config(),
        handler,
    );
    assert_eq!(text, last("ok"));
}

#[test]
fn malformed_requests_get_one_error_and_no_further_service() {
    let good = "GET /1 HTTP/1.1\r\nHost: a\r\n\r\n";
    let calls = AtomicUsize::new(0);
    let handler = |exchange| {
        calls.fetch_add(1, Ordering::Relaxed);
        echo(exchange)
    };
    let bad =
        "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n";
    let (text, result) = run(
        Script::text(&format!("{good}{bad}{good}")),
        config(),
        handler,
    );
    assert!(text.starts_with(&(ok("/1:") + "HTTP/1.1 400 Bad Request\r\n")));
    assert!(text.contains("Connection: close"));
    assert_eq!(
        (
            text.matches("HTTP/1.1").count(),
            calls.load(Ordering::Relaxed)
        ),
        (2, 1)
    );
    assert!(matches!(
        result,
        Err(Error::Parse(ParseError::AmbiguousLength))
    ));
    // Found inside the body, where the handler sees it first.
    let bad = "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n";
    let (text, result) = run(Script::text(&format!("{bad}{good}")), config(), echo);
    assert!(text.starts_with("HTTP/1.1 400 ") && text.matches("HTTP/1.1").count() == 1);
    assert!(matches!(
        result,
        Err(Error::Parse(ParseError::InvalidChunkSize))
    ));
    // The same error behind a handler that ignores the body.
    let (text, _) = run(Script::text(&format!("{bad}{good}")), config(), ignore);
    assert_eq!(text, ok("ok"));
    let connect = "CONNECT a:1 HTTP/1.1\r\nHost: a:1\r\n\r\n";
    let (text, _) = run(Script::text(&format!("{connect}{good}")), config(), echo);
    assert!(text.starts_with("HTTP/1.1 501 ") && text.matches("HTTP/1.1").count() == 1);
}

#[test]
fn each_wait_has_its_own_timeout() {
    let short = Duration::from_millis(20);
    let stalled = |text: &str| Script::new([Step::Data(text.into()), Step::Stall]);
    let mut idle = config();
    idle.idle_timeout = short;
    let (text, result) = run(stalled("GET /1 HTTP/1.1\r\nHost: a\r\n\r\n"), idle, echo);
    assert_eq!(text, ok("/1:"));
    result.unwrap();

    let mut header = config();
    header.header_timeout = short;
    let (text, result) = run(stalled("GET / HTTP/1.1\r\nHost"), header.clone(), echo);
    assert!(text.starts_with("HTTP/1.1 408 "));
    assert!(matches!(result, Err(Error::Timeout(_))));
    // The start of a later request does not wait for the idle timeout.
    let second = stalled("GET /1 HTTP/1.1\r\nHost: a\r\n\r\nGET");
    let (text, result) = run(second, header, echo);
    let rest = text.strip_prefix(&ok("/1:")).unwrap();
    assert!(rest.starts_with("HTTP/1.1 408 "));
    assert!(matches!(result, Err(Error::Timeout(_))));

    let mut body = config();
    body.body_timeout = short;
    let request = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\nab";
    let (text, result) = run(stalled(request), body, echo);
    assert!(text.starts_with("HTTP/1.1 408 "));
    assert!(matches!(result, Err(Error::Timeout(_))));

    let mut write = config();
    write.write_timeout = short;
    let (mut script, output) = Script::text("GET / HTTP/1.1\r\nHost: a\r\n\r\n");
    script.write_size = 0;
    let (text, result) = run((script, output), write, echo);
    assert_eq!(text, "");
    assert!(matches!(result, Err(Error::Timeout(_))));
}

#[test]
fn truncated_or_reset_input_ends_without_a_response() {
    for text in [
        "\r",
        "\r\n\r",
        "GET / HTTP/1.1\r\nHost",
        "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\nab",
    ] {
        let (text, result) = run(Script::text(text), config(), echo);
        assert_eq!(text, "");
        assert!(matches!(result, Err(Error::UnexpectedEof)));
    }
    let script = Script::new([Step::Data(b"GET".to_vec()), Step::Reset]);
    assert!(matches!(run(script, config(), echo).1, Err(Error::Io(_))));
    run(Script::text(""), config(), echo).1.unwrap();
    run(Script::text("\r\n"), config(), echo).1.unwrap();
}

#[test]
fn failing_and_panicking_handlers_only_end_their_connection() {
    let input = "GET / HTTP/1.1\r\nHost: a\r\n\r\n".repeat(2);
    let error = |text: &str| {
        assert!(text.starts_with("HTTP/1.1 500 ") && text.contains("Connection: close"));
        assert_eq!(text.matches("HTTP/1.1").count(), 1);
    };
    let (text, result) = run(Script::text(&input), config(), |_| async {
        Err(Error::other("private detail"))
    });
    error(&text);
    assert!(!text.contains("private"));
    assert!(matches!(result, Err(Error::Other(_))));
    // No response at all.
    let (text, _) = run(Script::text(&input), config(), |_| async { Ok(()) });
    error(&text);

    struct Bomb;
    impl Drop for Bomb {
        fn drop(&mut self) {
            panic!("destructor");
        }
    }
    let (text, result) = run(Script::text(&input), config(), |exchange| async move {
        let _exchange = exchange;
        std::panic::panic_any(Bomb);
    });
    error(&text);
    assert!(matches!(result, Err(Error::HandlerPanicked)));
    let (text, _) = run(
        Script::text(&input),
        config(),
        |_| -> std::future::Ready<Result<(), Error>> { panic!("before the future") },
    );
    error(&text);
    // A started response stays visibly incomplete.
    let (text, _) = run(Script::text(&input), config(), |mut exchange| async move {
        exchange.start(Status::OK, Headers::new(), None).await?;
        exchange.write(b"part").await?;
        panic!("midway");
    });
    assert!(text.ends_with("4\r\npart\r\n"));
}

#[test]
fn misuse_is_reported_and_an_invalid_response_can_be_replaced() {
    let handler = |mut exchange: Exchange<Script>| async move {
        let mut managed = Response::new(Status::OK);
        managed.headers.append("Content-Length", "9")?;
        assert!(matches!(
            exchange.respond(managed).await,
            Err(Error::Header(_))
        ));
        let invalid = [
            Response::new(Status::CONTINUE),
            Response::new(Status::NO_CONTENT).body("x"),
        ];
        for response in invalid {
            let result = exchange.respond(response).await;
            assert!(matches!(result, Err(Error::InvalidState(_))));
        }
        assert!(exchange.write(b"x").await.is_err() && exchange.finish().await.is_err());
        exchange.start(Status::OK, Headers::new(), Some(3)).await?;
        assert!(exchange
            .start(Status::OK, Headers::new(), None)
            .await
            .is_err());
        assert!(exchange.finish().await.is_err());
        assert!(exchange.write(b"four").await.is_err());
        exchange.write(b"abc").await?;
        exchange.finish().await?;
        assert!(exchange.write(b"x").await.is_err());
        Ok(())
    };
    let input = "GET / HTTP/1.1\r\nHost: a\r\n\r\n".repeat(2);
    let (text, result) = run(Script::text(&input), config(), handler);
    result.unwrap();
    assert_eq!(text, ok("abc").repeat(2));
    // A short fixed body cannot be followed by another response.
    let (text, _) = run(Script::text(&input), config(), |mut exchange| async move {
        exchange.start(Status::OK, Headers::new(), Some(3)).await?;
        exchange.write(b"ab").await
    });
    assert_eq!(text, ok("abc").trim_end_matches('c'));
}

#[test]
fn cancelled_reads_resume_and_cancelled_writes_close() {
    let short = Duration::from_millis(5);
    let head = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 4\r\n\r\n";
    let script = Script::new([
        Step::Data(format!("{head}ab").into()),
        Step::After("go", b"cd".to_vec()),
    ]);
    let (text, result) = run(script, config(), |mut exchange| async move {
        let mut bytes = [0; 4];
        assert_eq!(exchange.read(&mut bytes).await?, 2);
        let pending = ritsu::time::timeout(short, exchange.read(&mut bytes[2..])).await;
        assert!(pending.is_err());
        exchange.start(Status::OK, Headers::new(), Some(6)).await?;
        exchange.write(b"go").await?;
        assert_eq!(exchange.read(&mut bytes[2..]).await?, 2);
        exchange.write(&bytes).await
    });
    result.unwrap();
    assert_eq!(text, ok("goabcd"));

    let (mut script, output) = Script::text("GET / HTTP/1.1\r\nHost: a\r\n\r\n");
    script.write_size = 0;
    let (text, result) = run((script, output), config(), |mut exchange| async move {
        let response = Response::new(Status::OK);
        assert!(ritsu::time::timeout(short, exchange.respond(response))
            .await
            .is_err());
        assert!(exchange.write(b"x").await.is_err());
        Ok(())
    });
    assert!(matches!(result, Err(Error::InvalidState(_))));
    assert_eq!(text, "");
}

#[test]
fn shutdown_closes_idle_connections_and_finishes_active_ones() {
    let request = "GET / HTTP/1.1\r\nHost: a\r\n\r\n";
    // Cancelled while idle after one response.
    let token = CancellationToken::new();
    let (script, output) = Script::new([Step::Data(request.into()), Step::Stall]);
    let executor = ritsu::LocalExecutor::new();
    let connection = ServerConnection::new(script, config()).shutdown(token.clone());
    let served = executor.spawn_local(async move { connection.run(&ignore).await });
    executor.run_until(async {
        while output.text().is_empty() {
            ritsu::coop::yield_now().await;
        }
        token.cancel();
        let result = ritsu::time::timeout(Duration::from_secs(30), served).await;
        result.unwrap().unwrap().unwrap();
    });
    assert_eq!(output.text(), ok("ok"));
    // Cancelled inside a handler with another request already buffered.
    let token = CancellationToken::new();
    let (script, output) = Script::text(&request.repeat(2));
    let connection = ServerConnection::new(script, config()).shutdown(token.clone());
    let handler = |mut exchange: Exchange<Script>| {
        token.cancel();
        async move {
            assert!(exchange.shutdown_token().is_cancelled());
            exchange.respond(Response::new(Status::OK).body("ok")).await
        }
    };
    within(connection.run(&handler)).unwrap();
    assert_eq!(output.text(), last("ok"));
}

#[test]
fn an_arrived_request_has_only_the_idle_expiry_poll_to_finish_its_read() {
    let mut limits = config();
    limits.idle_timeout = Duration::ZERO;
    for interruptions in [0, 1, 2, 3, 100] {
        let (script, output) = Script::new(
            [Step::Data(
                b"GET /first HTTP/1.1\r\nHost: a\r\n\r\n".to_vec(),
            )]
            .into_iter()
            .chain(std::iter::repeat_with(|| Step::Interrupt).take(interruptions))
            .chain([Step::Data(
                b"GET /last HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n".to_vec(),
            )]),
        );
        within(ServerConnection::new(script, limits.clone()).run(&echo)).unwrap();
        let first = ok("/first:");
        if interruptions == 100 {
            assert_eq!(output.text(), first);
            assert!(output.reads() <= 1 + ritsu::coop::DEFAULT_BUDGET as usize);
        } else {
            assert_eq!(output.text(), first + &last("/last:"));
            assert_eq!(output.reads(), 2 + interruptions);
        }
    }
}

#[test]
fn shutdown_after_the_response_head_does_not_admit_a_later_request() {
    let get = "GET / HTTP/1.1\r\nHost: a\r\n\r\n";
    let (script, output) = Script::new([Step::Data(get.into()), Step::After("done", get.into())]);
    let connection = ServerConnection::new(script, config());
    within(connection.run(&|mut exchange| async move {
        exchange.start(Status::OK, Headers::new(), Some(4)).await?;
        exchange.shutdown_token().cancel();
        exchange.write(b"done").await
    }))
    .unwrap();
    assert_eq!(output.text(), ok("done"));
}

#[test]
fn dropping_the_connection_drops_the_handler() {
    struct Count<'a>(&'a AtomicUsize);
    impl Drop for Count<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let drops = AtomicUsize::new(0);
    let (script, output) = Script::text("GET / HTTP/1.1\r\nHost: a\r\n\r\n");
    let handler = |exchange: Exchange<Script>| {
        let count = Count(&drops);
        async move {
            let _held = (exchange, count);
            pending().await
        }
    };
    within(async {
        let serving = ServerConnection::new(script, config()).run(&handler);
        let limit = Duration::from_millis(5);
        assert!(ritsu::time::timeout(limit, serving).await.is_err());
    });
    assert_eq!((drops.load(Ordering::Relaxed), output.text().len()), (1, 0));
}

#[test]
fn an_exchange_that_ends_on_another_thread_always_returns() {
    // The end races with the wait that asks for its signal.
    const COUNT: usize = 300;
    let (lend, lent) = std::sync::mpsc::channel::<Exchange<Script>>();
    let worker = std::thread::spawn(move || {
        for mut exchange in lent {
            within(exchange.respond(Response::new(Status::OK).body("a"))).unwrap();
        }
    });
    let input = "GET / HTTP/1.1\r\nHost: a\r\n\r\n";
    let (text, result) = run(Script::text(&input.repeat(COUNT)), config(), |exchange| {
        lend.send(exchange).unwrap();
        std::future::ready(Ok(()))
    });
    result.unwrap();
    assert_eq!(text, ok("a").repeat(COUNT));
    drop(lend);
    worker.join().unwrap();

    let (text, _) = run(Script::text(input), config(), |exchange| {
        std::thread::spawn(move || {
            let _exchange = exchange;
            panic!("away from its handler");
        });
        std::future::ready(Ok(()))
    });
    assert!(text.starts_with("HTTP/1.1 500 "), "{text}");
}

#[test]
fn a_connection_future_can_move_between_threads() {
    fn assert_send<T: Send>(_: &T) {}
    let (script, _) = Script::text("");
    let serving = async move { ServerConnection::new(script, config()).run(&echo).await };
    assert_send(&serving);
}

#[test]
fn framing_bytes_do_not_extend_the_body_timeout() {
    let head = "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX: ";
    // The whole trailer takes several times the limit, each byte far less.
    let mut trailer = vec![b'x'; 200];
    trailer.extend_from_slice(b"\r\n\r\n");
    let script = Script::new([
        Step::Data(head.into()),
        Step::Drip(Duration::from_millis(5), trailer),
    ]);
    let mut config = config();
    config.body_timeout = Duration::from_millis(200);
    let (text, result) = run(script, config, echo);
    assert!(text.starts_with("HTTP/1.1 408 "));
    assert!(matches!(result, Err(Error::Timeout(_))));
}

#[test]
fn continue_reaches_a_waiting_peer_on_a_buffered_stream() {
    use ritsu::io::{AsyncRead, AsyncWrite};
    struct Buffered(Script, Vec<u8>);
    impl AsyncRead for Buffered {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> std::io::Result<usize> {
            self.0.read(dst).await
        }
    }
    impl AsyncWrite for Buffered {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> std::io::Result<usize> {
            self.1.extend_from_slice(src);
            Ok(src.len())
        }
        async fn flush(&mut self) -> std::io::Result<()> {
            if !self.1.is_empty() {
                assert_eq!(self.0.write(&self.1).await?, self.1.len());
                self.1.clear();
            }
            Ok(())
        }
    }
    let head = "POST / HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 1\r\n\r\n";
    let interim = "HTTP/1.1 100 Continue\r\n\r\n";
    let (stream, output) =
        Script::new([Step::Data(head.into()), Step::After(interim, b"a".to_vec())]);
    let mut config = config();
    config.body_timeout = Duration::ZERO;
    let connection = ServerConnection::new(Buffered(stream, Vec::new()), config);
    within(connection.run(&|mut exchange| async move {
        let body = exchange.read_to_end(1).await?;
        exchange.respond(Response::new(Status::OK).body(body)).await
    }))
    .unwrap();
    assert_eq!(output.text(), interim.to_owned() + &ok("a"));
}

#[test]
fn a_dropped_read_keeps_the_pending_permission_intact() {
    use ritsu::io::{AsyncRead, AsyncWrite};
    let head = "POST /a HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n";
    let expected = "HTTP/1.1 100 Continue\r\n\r\n";
    // Nothing, a part or everything of the interim response fits.
    for room in [head.len(), 30, 7, 1] {
        let (mut near, far) = common::pipe(room);
        let executor = ritsu::LocalExecutor::new();
        let handler = |mut exchange: Exchange<common::End>| async move {
            let mut body = Vec::new();
            for _ in 0..3 {
                let mut bytes = [0; 2];
                // Spend the budget, so the first poll cannot write.
                for _ in 0..ritsu::coop::DEFAULT_BUDGET {
                    ritsu::coop::checkpoint().await;
                }
                let mut read = Box::pin(exchange.read(&mut bytes));
                let polled =
                    std::future::poll_fn(|cx| std::task::Poll::Ready(read.as_mut().poll(cx))).await;
                drop(read);
                if let std::task::Poll::Ready(count) = polled {
                    body.extend_from_slice(&bytes[..count?]);
                }
            }
            body.extend(exchange.read_to_end(9).await?);
            assert_eq!(body, b"hi");
            exchange.respond(Response::new(Status::OK).body("ok")).await
        };
        let server = ServerConnection::new(far, config());
        let _server = executor.spawn_local(async move { server.run(&handler).await });
        let client = async {
            let mut sent = 0;
            while sent < head.len() {
                sent += near.write(&head.as_bytes()[sent..]).await.unwrap();
            }
            let mut text = String::new();
            let mut byte = [0];
            while text.len() < expected.len() {
                assert_eq!(near.read(&mut byte).await.unwrap(), 1);
                text.push(byte[0].into());
            }
            assert_eq!(text, expected);
            for byte in b"hi" {
                assert_eq!(near.write(&[*byte]).await.unwrap(), 1);
            }
            while !text.ends_with("\r\n\r\nok") {
                assert_eq!(near.read(&mut byte).await.unwrap(), 1);
                text.push(byte[0].into());
            }
            assert!(text[expected.len()..].starts_with("HTTP/1.1 200 OK"));
        };
        executor
            .run_until(ritsu::time::timeout(Duration::from_secs(30), client))
            .expect("test timed out");
    }
}

#[test]
fn ready_fragments_do_not_extend_head_or_drain_deadlines() {
    let split = |text: String| text.into_bytes().into_iter().map(|b| Step::Data(vec![b]));
    let mut limits = config();
    limits.header_timeout = Duration::ZERO;
    let head = format!(
        "GET / HTTP/1.1\r\nHost: a\r\nX: {}\r\n\r\n",
        "x".repeat(256)
    );
    let (text, result) = run(Script::new(split(head)), limits, echo);
    assert!(matches!(result, Err(Error::Timeout(Phase::RequestHead))));
    assert!(text.starts_with("HTTP/1.1 408 "), "{text}");

    let mut limits = config();
    limits.drain_timeout = Duration::ZERO;
    let first = "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n";
    let rest = format!(
        "0\r\nX: {}\r\n\r\nGET / HTTP/1.1\r\nHost: a\r\n\r\n",
        "x".repeat(256)
    );
    let input = [Step::Data(first.into())].into_iter().chain(split(rest));
    let (text, result) = run(Script::new(input), limits, ignore);
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(text, ok("ok"));
}

#[test]
fn ready_pieces_do_not_renew_the_body_total_timeout() {
    let mut limits = config();
    limits.body_total_timeout = Duration::ZERO;
    let input = Script::new([
        Step::Data("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\na".into()),
        Step::Data(b"b".into()),
    ]);
    let (text, result) = run(input, limits, echo);
    assert!(matches!(result, Err(Error::Timeout(Phase::Body))));
    assert!(text.starts_with("HTTP/1.1 408 "), "{text}");
}

#[test]
#[ignore = "loopback measurement with a 512 MiB upload"]
fn loopback_ready_upload_hits_the_body_total_timeout() {
    use std::{io::Write, net, time::Instant};

    const SIZE: usize = 512 << 20;
    let socket = ritsu::io::TcpListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = socket.local_addr().unwrap();
    let sender = std::thread::spawn(move || {
        let mut stream = net::TcpStream::connect(address).unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            stream,
            "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: {SIZE}\r\n\r\n"
        )
        .unwrap();
        let page = vec![b'x'; 64 << 10];
        for _ in 0..SIZE / page.len() {
            if stream.write_all(&page).is_err() {
                break;
            }
        }
    });
    let bytes = AtomicUsize::new(0);
    let elapsed = AtomicUsize::new(0);
    let mut limits = config();
    limits.body_total_timeout = Duration::from_millis(50);
    limits.max_body_bytes = Some(SIZE as u64);
    limits.min_body_rate = None;
    let result = within(async {
        let (stream, _) = socket.accept().await.unwrap();
        ServerConnection::new(stream, limits)
            .run(&|mut exchange| {
                let (bytes, elapsed) = (&bytes, &elapsed);
                async move {
                    let start = Instant::now();
                    let mut dst = [0; 1];
                    // Keep the receiver slower than the sender without adding waits.
                    let read = async {
                        loop {
                            let n = exchange.read(&mut dst).await?;
                            if n == 0 {
                                return Ok(());
                            }
                            bytes.fetch_add(n, Ordering::Relaxed);
                        }
                    };
                    let result = ritsu::time::timeout(Duration::from_millis(500), read)
                        .await
                        .unwrap_or(Err(Error::Timeout(Phase::Application(
                            "measurement watchdog",
                        ))));
                    elapsed.store(start.elapsed().as_micros() as usize, Ordering::Relaxed);
                    result
                }
            })
            .await
    });
    sender.join().unwrap();
    let (bytes, micros) = (bytes.into_inner(), elapsed.into_inner());
    eprintln!("{bytes} bytes in {micros} us; {result:?}");
    assert!(matches!(result, Err(Error::Timeout(Phase::Body))));
    assert!(bytes < SIZE);
}

#[test]
fn slow_but_steady_bodies_hit_the_total_and_rate_limits() {
    let head = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 200\r\n\r\n";
    let drip = || {
        Script::new([
            Step::Data(head.into()),
            Step::Drip(Duration::from_millis(5), vec![b'x'; 200]),
        ])
    };
    let mut total = config();
    total.body_total_timeout = Duration::from_millis(100);
    let mut rate = config();
    // The client manages at most 200 bytes per second.
    rate.min_body_rate = Some({
        let mut rate = BodyRate::default();
        rate.bytes_per_second = 10_000;
        rate.grace = Duration::from_millis(100);
        rate
    });
    for limited in [total, rate] {
        let (text, result) = run(drip(), limited.clone(), echo);
        assert!(text.starts_with("HTTP/1.1 408 "), "{text}");
        assert!(matches!(result, Err(Error::Timeout(_))));
        // Reads that a handler keeps cancelling do not reset the clock.
        let (text, _) = run(drip(), limited, |mut exchange| async move {
            loop {
                let mut piece = [0; 8];
                let read = exchange.read(&mut piece);
                let short = Duration::from_millis(1);
                match ritsu::time::timeout(short, read).await {
                    Ok(Ok(0)) => panic!("the body arrived"),
                    Ok(result) => drop(result?),
                    Err(_) => (),
                }
            }
        });
        assert!(text.starts_with("HTTP/1.1 408 "), "{text}");
    }
}

#[test]
fn time_spent_by_the_handler_is_not_charged_to_the_client() {
    let mut limited = config();
    limited.body_total_timeout = Duration::from_secs(1);
    limited.min_body_rate = Some({
        let mut rate = BodyRate::default();
        rate.bytes_per_second = 1;
        rate.grace = Duration::from_secs(1);
        rate
    });
    let input = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\nab";
    let (text, result) = run(Script::text(input), limited, |mut exchange| async move {
        let mut byte = [0];
        assert_eq!(exchange.read(&mut byte).await?, 1);
        ritsu::time::sleep(Duration::from_millis(2100)).await;
        exchange.read_to_end(9).await?;
        exchange.respond(Response::new(Status::OK).body("ok")).await
    });
    result.unwrap();
    assert_eq!(text, ok("ok"));
}

#[test]
fn the_default_configuration_rejects_a_trickled_body() {
    let mut config = ServerConfig::default();
    // Keep the default rate and shorten only the wait for this test.
    let rate = config.min_body_rate.as_mut().expect("a rate by default");
    rate.grace = Duration::from_millis(100);
    let head = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 200\r\n\r\n";
    let script = Script::new([
        Step::Data(head.into()),
        Step::Drip(Duration::from_millis(10), vec![b'x'; 200]),
    ]);
    let (text, result) = run(script, config, echo);
    assert!(text.starts_with("HTTP/1.1 408 "), "{text}");
    assert!(matches!(result, Err(Error::Timeout(_))));
}

#[test]
fn a_reader_that_trickles_loses_its_response() {
    use ritsu::{
        io::{AsyncRead, AsyncWrite},
        time::sleep,
    };
    let limited = |rate| {
        let mut config = config();
        config.min_response_rate = rate;
        config
    };
    // Every write makes progress, far below the required rate.
    let mut rate = BodyRate::default();
    rate.bytes_per_second = 100_000;
    rate.grace = Duration::from_millis(100);
    for (rate, complete) in [(Some(rate), false), (None, true)] {
        let (mut near, far) = common::pipe(50);
        let executor = ritsu::LocalExecutor::new();
        let handler = |mut exchange: Exchange<common::End>| async move {
            let response = Response::new(Status::OK).body(vec![b'x'; 10_000]);
            exchange.respond(response).await
        };
        let server = ServerConnection::new(far, limited(rate));
        let serving = executor.spawn_local(async move { server.run(&handler).await });
        let client = async {
            let request = b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";
            let mut sent = 0;
            while sent < request.len() {
                sent += near.write(&request[sent..]).await.unwrap();
            }
            let mut total = 0;
            loop {
                sleep(Duration::from_millis(2)).await;
                match near.read(&mut [0; 50]).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => total += n,
                }
            }
            drop(near);
            assert_eq!(total > 10_000, complete);
            let result = serving.await.unwrap();
            match complete {
                true => result.unwrap(),
                false => assert!(matches!(result, Err(Error::Timeout(Phase::Write)))),
            }
        };
        executor
            .run_until(ritsu::time::timeout(Duration::from_secs(30), client))
            .expect("test timed out");
    }
}

#[test]
fn one_byte_before_each_write_deadline_does_not_hold_a_response() {
    use ritsu::io::{AsyncRead, AsyncWrite};
    let mut config = config();
    config.write_timeout = Duration::from_millis(100);
    let mut rate = BodyRate::default();
    rate.grace = 3 * config.write_timeout;
    config.min_response_rate = Some(rate);
    let (mut near, far) = common::pipe(1);
    let handler = |mut exchange: Exchange<common::End>| async move {
        exchange.respond(Response::new(Status::OK).body("ok")).await
    };
    let client = async {
        for byte in b"GET / HTTP/1.1\r\nHost: a\r\n\r\n" {
            assert_eq!(near.write(&[*byte]).await.unwrap(), 1);
        }
        let mut total = 0;
        loop {
            ritsu::time::sleep(Duration::from_millis(80)).await;
            match near.read(&mut [0]).await {
                Ok(0) | Err(_) => return total,
                Ok(n) => total += n,
            }
        }
    };
    let server = ServerConnection::new(far, config);
    let (result, total) = within(ritsu::future::join(server.run(&handler), client));
    assert!(
        matches!(result, Err(Error::Timeout(Phase::Write))),
        "{result:?}"
    );
    // The grace covers three waits. Without the rate the peer gets all of it.
    assert!(total < 8, "{total}");
}

#[test]
fn a_body_limit_applies_to_reads_in_pieces() {
    let handler = |mut exchange: Exchange<Script>| async move {
        exchange.limit_body(4);
        let mut total = 0;
        loop {
            match exchange.read(&mut [0; 3]).await? {
                0 => break,
                n => total += n,
            }
        }
        let text = total.to_string();
        exchange.respond(Response::new(Status::OK).body(text)).await
    };
    let head = "POST / HTTP/1.1\r\nHost: a\r\n";
    for (body, fits) in [
        ("Content-Length: 4\r\n\r\nabcd", true),
        ("Content-Length: 5\r\nExpect: 100-continue\r\n\r\n", false),
        (
            "Transfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n0\r\n\r\n",
            true,
        ),
        (
            "Transfer-Encoding: chunked\r\n\r\n5\r\nabcde\r\n0\r\n\r\n",
            false,
        ),
    ] {
        // The limit ends with its request.
        let next = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\n\r\nx";
        let input = format!("{head}{body}{next}");
        let (text, result) = run(Script::text(&input), config(), handler);
        if fits {
            result.unwrap();
            assert_eq!(text, ok("4") + &ok("1"));
        } else {
            assert!(text.starts_with("HTTP/1.1 413 "), "{text}");
            assert!(matches!(result, Err(Error::BodyTooLarge)));
        }
    }
}

/// Count the body without setting a limit.
async fn count(mut exchange: Exchange<Script>) -> Result<(), Error> {
    if exchange.request().path() == "/large" {
        exchange.limit_body(6);
    }
    let mut total = 0;
    loop {
        match exchange.read(&mut [0; 3]).await? {
            0 => break,
            n => total += n,
        }
    }
    let text = total.to_string();
    exchange.respond(Response::new(Status::OK).body(text)).await
}

#[test]
fn every_body_has_a_limit_by_default() {
    let usual = ServerConfig::default().max_body_bytes.unwrap();
    assert_eq!(usual, 1 << 20);
    let small = |limit| {
        let mut config = config();
        config.max_body_bytes = limit;
        config
    };
    let sized = |path: &str, n: u64| {
        let body = "x".repeat(n as usize);
        format!("POST {path} HTTP/1.1\r\nHost: a\r\nContent-Length: {n}\r\n\r\n{body}")
    };
    // Extensions and chunk sizes do not count, only the decoded bytes.
    let chunked = |path: &str, n: u64| {
        let body = "1;ab=cd\r\nx\r\n".repeat(n as usize);
        format!(
            "POST {path} HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n{body}0\r\n\r\n"
        )
    };
    for announced in [true, false] {
        let request = |path: &str, n| match announced {
            true => sized(path, n),
            false => chunked(path, n),
        };
        for (config, path, fits) in [
            (small(Some(4)), "/", 4),
            (small(Some(0)), "/", 0),
            // A handler can raise the limit for its route.
            (small(Some(4)), "/large", 6),
        ] {
            let (text, result) = run(
                Script::text(&(request(path, fits) + &request("/", 0))),
                config.clone(),
                count,
            );
            result.unwrap();
            assert_eq!(text, ok(&fits.to_string()) + &ok("0"));

            let input = request(path, fits + 1) + &request("/", 0);
            let (text, result) = run(Script::text(&input), config, count);
            assert!(text.starts_with("HTTP/1.1 413 "), "{text}");
            assert_eq!(text.matches("HTTP/1.1").count(), 1);
            assert!(matches!(result, Err(Error::BodyTooLarge)));
        }
    }
    // Large bodies of both kinds under the default, and without a limit.
    let large = |n: u64| {
        let half = "x".repeat(n as usize / 2);
        let size = half.len();
        let rest = n - 2 * size as u64;
        let tail = if rest > 0 { "1\r\nx\r\n" } else { "" };
        format!(
            "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n\
             {size:x}\r\n{half}\r\n{size:x}\r\n{half}\r\n{tail}0\r\n\r\n"
        )
    };
    for input in [sized("/", usual), large(usual)] {
        let (text, result) = run(Script::text(&input), config(), count);
        result.unwrap();
        assert_eq!(text, ok(&usual.to_string()));
    }
    for input in [sized("/", usual + 1), large(usual + 1)] {
        let (text, result) = run(Script::text(&input), config(), count);
        assert!(text.starts_with("HTTP/1.1 413 "), "{text}");
        assert!(matches!(result, Err(Error::BodyTooLarge)));
        let (_, result) = run(Script::text(&input), small(None), count);
        result.unwrap();
    }
}

#[test]
fn a_body_over_the_default_is_refused_before_it_is_requested() {
    // The announced length decides, so no permission is sent.
    let input = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1048577\r\n\
         Expect: 100-continue\r\n\r\n";
    for handler in [true, false] {
        let read = move |mut exchange: Exchange<Script>| async move {
            if handler {
                exchange.read(&mut [0; 9]).await?;
            } else {
                // A larger argument does not raise the limit of the server.
                exchange.read_to_end(1 << 30).await?;
            }
            Ok(())
        };
        let (text, result) = run(Script::text(input), config(), read);
        assert!(text.starts_with("HTTP/1.1 413 "), "{text}");
        assert!(matches!(result, Err(Error::BodyTooLarge)));
    }
}

#[test]
fn head_and_body_leave_in_one_call_and_survive_every_partial_write() {
    let respond = |size: usize| {
        move |mut exchange: Exchange<Script>| async move {
            let body: Vec<u8> = (0..size).map(|n| b'a' + (n % 26) as u8).collect();
            exchange.respond(Response::new(Status::OK).body(body)).await
        }
    };
    let input = "GET / HTTP/1.1\r\nHost: a\r\n\r\n".repeat(2);
    let body =
        |size: usize| -> String { (0..size).map(|n| (b'a' + (n % 26) as u8) as char).collect() };
    // Copied behind the head, passed beside it, and beyond any copy.
    for size in [0, 100, 600, 9000] {
        let expected = ok(&body(size)).repeat(2);
        for (vectored, calls) in [(true, 1), (false, 1 + usize::from(size > 8192))] {
            let (mut script, output) = Script::text(&input);
            script.vectored = vectored;
            let (text, result) = run((script, output.clone()), config(), respond(size));
            result.unwrap();
            assert_eq!(text, expected);
            assert_eq!(output.writes(), 2 * calls, "{size} {vectored}");
        }
    }
    // Ends calls inside the head, between both and inside the body.
    let expected = ok(&body(600)).repeat(2);
    for most in 1..300 {
        let (mut script, output) = Script::text(&input);
        (script.vectored, script.write_size) = (true, most);
        let (text, result) = run((script, output), config(), respond(600));
        result.unwrap();
        assert_eq!(text, expected, "{most}");
    }
}
