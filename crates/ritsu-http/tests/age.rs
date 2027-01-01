//! The default limits over hours, in virtual time.
mod common;
use common::{Script, Step};
use ritsu::{
    io::{AsyncRead, Transfer},
    time::{now, sleep, TestClock},
    LocalExecutor,
};
use ritsu_http::Phase;
use ritsu_http::{
    proto::{Headers, Method, ParseError, Status},
    Body, ClientConnection, ConnectionConfig, Error, Exchange, Response, ServerConfig,
    ServerConnection,
};
use std::{future::Future, time::Duration};

const HOUR: Duration = Duration::from_secs(3600);
const GET: &str = "GET / HTTP/1.1\r\nHost: a\r\n\r\n";
const KEPT: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
const LAST: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok";

/// The output, the result and the duration of a connection with the defaults.
fn run<F: Future<Output = Result<(), Error>>>(
    steps: impl IntoIterator<Item = Step>,
    handler: impl Fn(Exchange<Script>) -> F,
) -> (String, Result<(), Error>, Duration) {
    let (script, output) = Script::new(steps);
    let connection = ServerConnection::new(script, ServerConfig::default());
    let (result, time) = TestClock::new().run_until(&LocalExecutor::new(), async {
        let start = now();
        let result = connection.run(&handler).await;
        (result, now() - start)
    });
    (output.text(), result, time)
}

async fn answer(mut exchange: Exchange<Script>) -> Result<(), Error> {
    exchange.respond(Response::new(Status::OK).body("ok")).await
}

#[test]
fn split_empty_line_returns_to_idle() {
    let steps = [
        data(GET),
        data("\r"),
        Step::Pause(Duration::from_secs(1)),
        data("\n"),
        Step::Pause(Duration::from_secs(20)),
        data(GET),
    ];
    let (text, result, _) = run(steps, answer);
    assert_eq!(text, KEPT.repeat(2));
    result.unwrap();
}

#[test]
fn split_empty_line_allows_idle_shutdown() {
    let (script, output) = Script::new([
        data(GET),
        data("\r"),
        Step::Pause(Duration::from_secs(1)),
        data("\n"),
        Step::Stall,
    ]);
    let stop = ritsu::sync::CancellationToken::new();
    let connection = ServerConnection::new(script, ServerConfig::default()).shutdown(stop.clone());
    TestClock::new().run_until(&LocalExecutor::new(), async {
        let start = now();
        let shutdown = async {
            sleep(Duration::from_secs(2)).await;
            stop.cancel();
        };
        let (result, ()) = ritsu::future::join(connection.run(&answer), shutdown).await;
        result.unwrap();
        assert_eq!(now() - start, Duration::from_secs(2));
    });
    assert_eq!(output.text(), KEPT);
}

#[test]
fn split_empty_line_requires_lf_and_bounds_a_lone_cr() {
    let (text, result, _) = run([data(GET), data("\r"), data(GET)], answer);
    assert!(matches!(result, Err(Error::Parse(ParseError::BareCr))));
    assert!(text.starts_with(&format!("{KEPT}HTTP/1.1 400 ")), "{text}");

    // Neither a lone CR nor a partial request after LF is idle.
    for suffix in [
        vec![],
        vec![Step::Pause(Duration::from_secs(5)), data("\nG")],
    ] {
        let steps = [data(GET), data("\r")]
            .into_iter()
            .chain(suffix)
            .chain([Step::Stall]);
        let (text, result, time) = run(steps, answer);
        assert!(matches!(result, Err(Error::Timeout(Phase::RequestHead))));
        assert!(text.starts_with(&format!("{KEPT}HTTP/1.1 408 ")), "{text}");
        assert!(time <= Duration::from_secs(11), "{time:?}");
    }
}

#[test]
fn cancelling_a_read_does_not_refund_elapsed_body_time() {
    let (script, _) = Script::new([
        data("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\n\r\n"),
        Step::Stall,
    ]);
    let mut config = ServerConfig::default();
    config.body_total_timeout = Duration::from_secs(5);
    config.min_body_rate = None;
    let connection = ServerConnection::new(script, config);
    let handler = |mut exchange: Exchange<Script>| async move {
        let start = now();
        let mut byte = [0];
        let first = ritsu::time::timeout(Duration::from_secs(2), exchange.read(&mut byte)).await;
        assert!(first.is_err());
        let second = exchange.read(&mut byte).await;
        assert!(matches!(second, Err(Error::Timeout(Phase::Body))));
        assert_eq!(now() - start, Duration::from_secs(5));
        Ok(())
    };
    TestClock::new()
        .run_until(&LocalExecutor::new(), connection.run(&handler))
        .unwrap();
}

#[test]
fn buffered_chunk_end_at_body_deadline_is_not_a_timeout() {
    let limit = Duration::from_secs(5);
    for (framing, body, last_byte, trailer) in [
        ("Content-Length: 2", "xy", Some(b'y'), None),
        (
            "Transfer-Encoding: chunked",
            "1\r\nx\r\n0\r\n\r\n",
            None,
            None,
        ),
        (
            "Transfer-Encoding: chunked",
            "1\r\nx\r\n0\r\nX-Last: yes\r\n\r\n",
            None,
            Some("yes"),
        ),
    ] {
        for arrival in [limit - Duration::from_nanos(1), limit] {
            let head = format!("POST / HTTP/1.1\r\nHost: a\r\n{framing}\r\n\r\n");
            let arrived = format!("{body}{GET}");
            let (script, output) = Script::new([data(&head), Step::Pause(arrival), data(&arrived)]);
            let mut config = ServerConfig::default();
            config.body_total_timeout = limit;
            config.min_body_rate = None;
            let reads = output.clone();
            let handler = |mut exchange: Exchange<Script>| {
                let reads = reads.clone();
                async move {
                    if exchange.request().method == Method::Post {
                        let start = now();
                        let mut byte = [0];
                        assert_eq!(exchange.read(&mut byte).await?, 1);
                        assert_eq!(byte, *b"x");
                        assert_eq!(now() - start, arrival);
                        let before = reads.reads();
                        // The remaining payload and terminal framing are already buffered.
                        if let Some(last_byte) = last_byte {
                            assert_eq!(exchange.read(&mut byte).await?, 1);
                            assert_eq!(byte, [last_byte]);
                        }
                        assert_eq!(exchange.read(&mut byte).await?, 0);
                        assert_eq!(reads.reads(), before);
                        assert_eq!(
                            exchange.trailers().and_then(|h| h.get_str("x-last")),
                            trailer
                        );
                    }
                    answer(exchange).await
                }
            };
            let result = TestClock::new().run_until(
                &LocalExecutor::new(),
                ServerConnection::new(script, config).run(&handler),
            );
            assert!(result.is_ok(), "{arrival:?}: {result:?}");
            assert_eq!(output.text(), KEPT.repeat(2));
        }
    }
}

#[test]
fn expired_body_does_not_fetch_missing_terminal_framing() {
    let limit = Duration::from_secs(5);
    let (script, output) = Script::new([
        data("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n"),
        Step::Pause(limit),
        data("1\r\nx\r\n0\r\nX-Last:"),
        data(" yes\r\n\r\n"),
    ]);
    let mut config = ServerConfig::default();
    config.body_total_timeout = limit;
    config.min_body_rate = None;
    let handler = |mut exchange: Exchange<Script>| {
        let output = output.clone();
        async move {
            let mut byte = [0];
            assert_eq!(exchange.read(&mut byte).await?, 1);
            let reads = output.reads();
            let result = exchange.read(&mut byte).await;
            assert_eq!(output.reads(), reads);
            assert!(matches!(result, Err(Error::Timeout(Phase::Body))));
            result.map(|_| ())
        }
    };
    let result = TestClock::new().run_until(
        &LocalExecutor::new(),
        ServerConnection::new(script, config).run(&handler),
    );
    assert!(matches!(result, Err(Error::Timeout(Phase::Body))));
}

/// One body read that is woken by chunk framing at the total deadline, with more
/// input following each after this long. Returns its result and refills, and the
/// same for the read after it.
fn framing_at_expiry(gap: Duration, rest: Vec<&str>) -> [(Result<usize, Error>, usize); 2] {
    let limit = Duration::from_secs(5);
    let head = "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n";
    let mut steps = vec![data(head), Step::Pause(limit), data("1;e")];
    for piece in rest {
        steps.extend([Step::Pause(gap), data(piece)]);
    }
    let (script, output) = Script::new(steps);
    let mut config = ServerConfig::default();
    config.body_total_timeout = limit;
    config.min_body_rate = None;
    let seen = std::cell::RefCell::new(Vec::new());
    let handler = |mut exchange: Exchange<Script>| {
        let (output, seen) = (output.clone(), &seen);
        async move {
            let start = now();
            for _ in 0..2 {
                let before = output.reads();
                let result = exchange.read(&mut [0]).await;
                seen.borrow_mut().push((result, output.reads() - before));
            }
            assert_eq!(now() - start, limit);
            Ok(())
        }
    };
    let _ = TestClock::new().run_until(
        &LocalExecutor::new(),
        ServerConnection::new(script, config).run(&handler),
    );
    seen.into_inner().try_into().expect("two reads")
}

#[test]
fn a_running_body_read_ends_within_one_budget_after_expiry() {
    // Ready input behind the framing is read and returned. The next read is
    // refused without touching the transport.
    let [first, next] = framing_at_expiry(Duration::ZERO, vec!["\r\nx", "\r\n0\r\n\r\n"]);
    assert!(matches!(first, (Ok(1), 2)), "{first:?}");
    assert!(
        matches!(next, (Err(Error::Timeout(Phase::Body)), 0)),
        "{next:?}"
    );
    // Input that is not ready is not waited for.
    let [first, _] = framing_at_expiry(Duration::from_nanos(1), vec!["\r\nx"]);
    assert!(
        matches!(first.0, Err(Error::Timeout(Phase::Body))),
        "{first:?}"
    );
    // A peer cannot stretch the read with ready framing.
    let [(result, reads), _] = framing_at_expiry(Duration::ZERO, vec!["a"; 1000]);
    assert!(
        matches!(result, Err(Error::Timeout(Phase::Body))),
        "{result:?}"
    );
    assert!(reads <= 1 + ritsu::coop::DEFAULT_BUDGET as usize, "{reads}");
}

#[test]
fn client_timeout_is_per_response_piece_and_does_not_age_the_upload() {
    let piece = Duration::from_secs(5);
    let delay = 4 * piece;
    let (script, output) = Script::new([
        Step::After(
            "0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n".to_vec(),
        ),
        Step::Drip(piece, b"abc".to_vec()),
        Step::Miss,
        Step::Stall,
    ]);
    let mut config = ConnectionConfig::default();
    config.response_timeout = piece;
    config.write_stall_timeout = piece;
    config.body_timeout = piece;
    TestClock::new().run_until(&LocalExecutor::new(), async {
        let mut client = ClientConnection::new(script, config);
        let host = Headers::from_pairs([("Host", "a")]).unwrap();
        let body = Body::stream(
            None,
            ritsu::stream::unfold(Some(()), move |more| async move {
                more?;
                sleep(delay).await;
                Some((Ok(b"upload".to_vec()), None))
            }),
        );
        let start = now();
        client.send(&Method::Post, "/", &host, body).await.unwrap();
        assert_eq!(now() - start, delay);
        assert_eq!(client.read_to_end(3).await.unwrap(), b"abc");
        assert_eq!(now() - start, delay + 3 * piece);
        assert!(client.is_reusable());
        let next = client.send(&Method::Get, "/next", &host, b"").await;
        assert!(
            matches!(next, Err(Error::Timeout(Phase::ResponseHead))),
            "{next:?}"
        );
        assert_eq!(now() - start, delay + 4 * piece);
        assert!(!client.is_reusable());
        let writes = output.writes();
        let retry = client.send(&Method::Get, "/retry", &host, b"").await;
        assert!(matches!(retry, Err(Error::InvalidState(_))), "{retry:?}");
        assert_eq!(output.writes(), writes);
    });
}

#[test]
fn interrupted_writes_do_not_restart_the_progress_timeout() {
    struct Interrupted(Script, bool);
    impl AsyncRead for Interrupted {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> std::io::Result<usize> {
            self.0.read(dst).await
        }
    }
    impl ritsu::io::AsyncWrite for Interrupted {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> std::io::Result<usize> {
            sleep(Duration::from_secs(4)).await;
            if std::mem::take(&mut self.1) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            self.0.write(src).await
        }
    }
    // Two attempts take eight seconds. A retry has all that is left, and no more.
    for (limit, writes) in [(5, 0), (10, 2)] {
        let (script, output) = Script::text(&GET.repeat(2));
        let mut config = ServerConfig::default();
        config.write_timeout = Duration::from_secs(limit);
        config.min_response_rate = None;
        let connection = ServerConnection::new(Interrupted(script, true), config);
        let result = TestClock::new().run_until(&LocalExecutor::new(), async {
            connection
                .run(&|mut exchange| async move {
                    exchange.respond(Response::new(Status::OK)).await
                })
                .await
        });
        if writes == 0 {
            assert!(
                matches!(result, Err(Error::Timeout(Phase::Write))),
                "{result:?}"
            );
        } else {
            result.unwrap();
        }
        assert_eq!(output.writes(), writes);
    }
}

#[test]
fn a_connection_that_is_never_idle_ends_with_an_announced_close() {
    let steps = (0..200).flat_map(|_| [Step::Pause(Duration::from_secs(59)), data(GET)]);
    let (text, result, time) = run(steps, answer);
    result.unwrap();
    // The request after 61 pauses is the last within the hour.
    assert_eq!(text, KEPT.repeat(61) + LAST);
    assert!(time < HOUR + Duration::from_secs(60), "{time:?}");
}

#[test]
fn a_long_poll_gets_its_whole_answer_after_the_greatest_age() {
    let (text, result, time) = run([data(GET), data(GET), Step::Stall], |exchange| async {
        sleep(2 * HOUR).await;
        answer(exchange).await
    });
    result.unwrap();
    assert_eq!(text, LAST);
    assert!(time >= 2 * HOUR);
}

#[test]
fn a_stream_of_events_continues_beyond_the_greatest_age() {
    let steps = [data(GET), data(GET), Step::Stall];
    let (text, result, _) = run(steps, |mut exchange| async move {
        exchange.start(Status::OK, Headers::new(), None).await?;
        for _ in 0..4 {
            sleep(HOUR).await;
            exchange.write(b"event").await?;
        }
        exchange.finish().await
    });
    result.unwrap();
    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let body = "5\r\nevent\r\n".repeat(4) + "0\r\n\r\n";
    let first = format!("{head}{body}");
    let second = first.replace("Transfer", "Connection: close\r\nTransfer");
    // The first head came too early to announce the end, the second does.
    assert_eq!(text, first + &second);
}

#[test]
fn an_upgraded_connection_has_no_greatest_age() {
    let offer = "GET / HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n";
    let steps = [data(offer), Step::Pause(5 * HOUR), data("late")];
    let (text, result, _) = run(steps, |exchange| async {
        let fields = [("Connection", "Upgrade"), ("Upgrade", "echo")];
        let mut stream = exchange.upgrade(Headers::from_pairs(fields)?).await?;
        let mut piece = [0; 4];
        let count = stream.read(&mut piece).await?;
        Ok(Transfer::new(&piece[..count])
            .write_all(&mut stream)
            .await?)
    });
    result.unwrap();
    assert!(text.ends_with("\r\n\r\nlate"), "{text}");
}

/// Send the largest body that the defaults accept at this many bytes a second.
fn upload(rate: usize) -> (String, Result<(), Error>, Duration) {
    let size = 1 << 20;
    let head = format!("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\n\r\n");
    let body = vec![b'x'; size];
    let pieces = body.chunks(rate).flat_map(|piece| {
        let piece = Step::Data(piece.into());
        [Step::Pause(Duration::from_secs(1)), piece]
    });
    run(
        [data(&head)].into_iter().chain(pieces),
        |mut exchange| async {
            exchange.read_to_end(usize::MAX).await?;
            answer(exchange).await
        },
    )
}

#[test]
fn the_default_configuration_bounds_the_whole_time_of_a_body() {
    // Fast enough for the smallest rate, which alone allows 73 minutes.
    let (text, result, time) = upload(300);
    assert!(text.starts_with("HTTP/1.1 408 "), "{text} {time:?}");
    assert!(matches!(result, Err(Error::Timeout(_))));
    assert!(time < Duration::from_secs(602), "{time:?}");
    // 16 kbit/s, less than a poor mobile connection.
    let (text, result, _) = upload(2000);
    result.unwrap();
    assert_eq!(text, KEPT);
}

#[test]
fn flushes_share_the_response_rate_budget_with_writes() {
    struct SlowFlush(Script);
    impl AsyncRead for SlowFlush {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> std::io::Result<usize> {
            self.0.read(dst).await
        }
    }
    impl ritsu::io::AsyncWrite for SlowFlush {
        async fn write<'a>(&'a mut self, data: &'a [u8]) -> std::io::Result<usize> {
            Ok(data.len())
        }
        async fn flush(&mut self) -> std::io::Result<()> {
            sleep(Duration::from_secs(20)).await;
            Ok(())
        }
    }
    let stream = SlowFlush(Script::text(GET).0);
    let connection = ServerConnection::new(stream, ServerConfig::default());
    let result = TestClock::new().run_until(&LocalExecutor::new(), async {
        connection
            .run(&|mut exchange: Exchange<SlowFlush>| async move {
                exchange.start(Status::OK, Headers::new(), Some(1)).await?;
                exchange.write(b"a").await?;
                exchange.finish().await
            })
            .await
    });
    // Each flush fits 30 seconds, but the two together exceed the grace period.
    assert!(
        matches!(result, Err(Error::Timeout(Phase::Write))),
        "{result:?}"
    );
}

fn data(text: &str) -> Step {
    Step::Data(text.into())
}
