//! Replay each prefix with a fresh connection. Each stream operation suspends once.
mod common;
use common::{within, Script, Step};
use ritsu::{
    coop::yield_now,
    io::{AsyncRead, AsyncWrite},
};
use ritsu_http::{
    proto::{Headers, Status},
    Error, Exchange, Monitor, Response, ServerConfig, ServerConnection,
};
use std::{
    cell::RefCell,
    future::{poll_fn, Future},
    io,
    task::Poll,
};

struct Paused(Script);

impl AsyncRead for Paused {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        yield_now().await;
        self.0.read(dst).await
    }
}

impl AsyncWrite for Paused {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        yield_now().await;
        self.0.write(src).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        yield_now().await;
        Ok(())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        yield_now().await;
        Ok(())
    }
}

const LAST: &str = "GET /last HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n";

async fn handle(mut exchange: Exchange<Paused>) -> Result<(), Error> {
    yield_now().await;
    match exchange.request().target.as_str() {
        "/read" => {
            assert_eq!(exchange.read_to_end(8).await?, b"ab");
            exchange.start(Status::OK, Headers::new(), None).await?;
            exchange.write(b"answer").await
        }
        "/upgrade" => {
            drop(
                exchange
                    .upgrade(Headers::from_pairs([("Upgrade", "echo")])?)
                    .await?,
            );
            Ok(())
        }
        "/fail" => panic!("handler failed"),
        "/large" => {
            exchange
                .start(Status::OK, Headers::new(), Some(9000))
                .await?;
            exchange.write(&[b'x'; 9000]).await?;
            exchange.finish().await
        }
        "/last" | "/drain" => exchange.respond(Response::new(Status::OK).body("ok")).await,
        _ => panic!("unexpected request"),
    }
}

fn replay(input: &[&str], requests: u64, statuses: &[&str], fails: bool) {
    for polls in 0..100 {
        let (mut script, output) = Script::new(input.iter().map(|s| Step::Data((*s).into())));
        script.write_size = 4096;
        let monitor = Monitor::new();
        let connection =
            ServerConnection::new(Paused(script), ServerConfig::default()).monitor(monitor.clone());
        let (result, stats, before) = within(async {
            let mut future = Box::pin(connection.run(&handle));
            let mut result = Poll::Pending;
            for _ in 0..polls {
                result = poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await;
                if result.is_ready() {
                    break;
                }
            }
            let snapshot = (result, monitor.stats(), output.bytes());
            drop(future);
            snapshot
        });
        assert!(output.sole_owner());
        assert_eq!(monitor.stats().requests, 0);
        assert_eq!(monitor.stats().total_requests, stats.total_requests);
        assert_eq!(output.bytes(), before);
        let text = output.text();
        let seen: Vec<_> = text.split("HTTP/1.1 ").skip(1).map(|s| &s[..3]).collect();
        assert!(statuses.starts_with(&seen), "{polls}: {text}");
        assert!(stats.total_requests <= requests);
        if stats.total_requests == 2 {
            assert!(
                text.contains("\r\n\r\nok") || text.contains("\r\n0\r\n\r\n"),
                "{text}"
            );
        }
        if let Poll::Ready(result) = result {
            assert_eq!(result.is_err(), fails, "{result:?}");
            assert_eq!(stats.total_requests, requests);
            assert_eq!(seen, statuses);
            assert!(polls > 1);
            return;
        }
    }
    panic!("connection never completed: {input:?}");
}

#[test]
fn drop_after_each_poll() {
    replay(
        &[
            "POST /read HTTP/1.1\r\n",
            "Host: h\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n",
            "a",
            "b",
            LAST,
        ],
        2,
        &["100", "200", "200"],
        false,
    );
    replay(
        &[
            "POST /drain HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n",
            "1\r\na\r\n0\r\n",
            &format!("\r\n{LAST}"),
        ],
        2,
        &["200", "200"],
        false,
    );
    replay(
        &[
            "GET /upgrade HTTP/1.1\r\nHost: h\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n",
            LAST,
        ],
        1,
        &["101"],
        false,
    );
    replay(
        &["GET /fail HTTP/1.1\r\nHost: h\r\n\r\n", LAST],
        1,
        &["500"],
        true,
    );
    replay(
        &["GET / HTTP/1.1\r\nHost: h\r\nExpect: other\r\nContent-Length: 1\r\n\r\n"],
        0,
        &["417"],
        true,
    );
    replay(&["GET / HTTP/1.1\r\nBad Header\r\n\r\n"], 0, &["400"], true);
    replay(
        &["GET /large HTTP/1.1\r\nHost: h\r\n\r\n"],
        1,
        &["200"],
        false,
    );
    replay(
        &[
            "POST /drain HTTP/1.1\r\nHost: h\r\nContent-Length: 999\r\n\r\n",
            LAST,
        ],
        1,
        &["200"],
        false,
    );
    replay(&[], 0, &[], false);
}

#[test]
fn direct_body_resumes_after_a_pending_poll_and_leaves_the_pipeline() {
    const SIZE: usize = 32768;
    for chunked in [false, true] {
        let (head, suffix) = if chunked {
            (
                "POST /wide HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n8000\r\n"
                    .to_owned(),
                format!("\r\n0\r\nX-End: yes\r\n\r\n{LAST}"),
            )
        } else {
            (
                format!("POST /wide HTTP/1.1\r\nHost: h\r\nContent-Length: {SIZE}\r\n\r\n"),
                LAST.to_owned(),
            )
        };
        let payload_and_next = [vec![b'x'; SIZE], suffix.into_bytes()].concat();
        let (script, output) = Script::new([Step::Data(head.into()), Step::Data(payload_and_next)]);
        let connection = ServerConnection::new(Paused(script), ServerConfig::default());
        within(connection.run(&|mut exchange| async move {
            if exchange.request().target == "/wide" {
                let mut body = vec![b'!'; SIZE + 1];
                let mut read = Box::pin(exchange.read(&mut body));
                poll_fn(|cx| {
                    assert!(read.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
                drop(read);
                assert!(body.iter().all(|&b| b == b'!'));
                assert_eq!(exchange.read(&mut body).await?, SIZE);
                assert!(body[..SIZE].iter().all(|&b| b == b'x'));
                assert_eq!(body[SIZE], b'!', "framing byte exposed");
                assert_eq!(exchange.read(&mut body).await?, 0);
                if chunked {
                    assert_eq!(exchange.trailers().unwrap().get_str("x-end"), Some("yes"));
                }
            } else {
                assert_eq!(exchange.request().target, "/last");
            }
            exchange.respond(Response::new(Status::OK).body("ok")).await
        }))
        .unwrap();
        assert_eq!(output.text().matches("HTTP/1.1 200 OK").count(), 2);
    }
}

#[test]
fn direct_body_survives_short_and_cancelled_reads_at_every_boundary() {
    // Around one read page, the direct read's cap and several of either.
    let sizes = [16384, 16385, 32768, 65536, 65537, 200_000];
    let rooms = [16384, 16385, 65536, 100_000, 300_000];
    let pieces = [4095, 4096, 16383, 16385, 70_000];
    for (size, room, piece) in sizes
        .into_iter()
        .flat_map(|s| rooms.map(|r| (s, r)))
        .flat_map(|(s, r)| pieces.map(|p| (s, r, p)))
    {
        for chunked in [false, true] {
            let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let mut wire = if chunked {
                format!("POST /wide HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n{size:x}\r\n")
            } else {
                format!("POST /wide HTTP/1.1\r\nHost: h\r\nContent-Length: {size}\r\n\r\n")
            }
            .into_bytes();
            wire.extend_from_slice(&payload);
            if chunked {
                wire.extend_from_slice(b"\r\n0\r\n\r\n");
            }
            wire.extend_from_slice(LAST.as_bytes());
            let (script, output) = Script::new(wire.chunks(piece).map(|p| Step::Data(p.to_vec())));
            let connection = ServerConnection::new(Paused(script), ServerConfig::default());
            let expected = &payload;
            within(connection.run(&|mut exchange| async move {
                if exchange.request().target == "/wide" {
                    let mut got = Vec::new();
                    let mut buffer = vec![0; room];
                    loop {
                        // Poll once and drop a pending read, then read again.
                        let first = {
                            let mut read = Box::pin(exchange.read(&mut buffer));
                            poll_fn(|cx| Poll::Ready(read.as_mut().poll(cx))).await
                        };
                        let n = match first {
                            Poll::Ready(n) => n?,
                            Poll::Pending => exchange.read(&mut buffer).await?,
                        };
                        if n == 0 {
                            break;
                        }
                        got.extend_from_slice(&buffer[..n]);
                    }
                    assert!(got == *expected, "{size} {room} {piece} {chunked}");
                }
                exchange.respond(Response::new(Status::OK).body("ok")).await
            }))
            .unwrap();
            assert_eq!(output.text().matches("HTTP/1.1 200 OK").count(), 2);
        }
    }
}

#[test]
fn a_pending_direct_read_cannot_bypass_the_body_deadline() {
    let (script, _) = Script::new([
        Step::Data("POST /wide HTTP/1.1\r\nHost: h\r\nContent-Length: 32768\r\n\r\n".into()),
        Step::Stall,
    ]);
    let mut limits = ServerConfig::default();
    limits.body_timeout = std::time::Duration::ZERO;
    let result = within(ServerConnection::new(Paused(script), limits).run(
        &|mut exchange| async move {
            let mut bytes = vec![b'!'; 32768];
            let error = exchange.read(&mut bytes).await.unwrap_err();
            assert!(matches!(error, Error::Timeout(ritsu_http::Phase::Body)));
            assert!(bytes.iter().all(|&b| b == b'!'));
            assert!(matches!(
                exchange.read(&mut bytes).await,
                Err(Error::InvalidState(_))
            ));
            Err(error)
        },
    ));
    assert!(matches!(
        result,
        Err(Error::Timeout(ritsu_http::Phase::Body))
    ));
}

#[test]
fn finish_rejects_a_cancelled_fixed_write_even_if_its_length_was_debited() {
    for explicit in [false, true] {
        let (mut script, output) = Script::text(LAST);
        script.write_size = 2;
        let connection = ServerConnection::new(Paused(script), ServerConfig::default());
        let result = within(connection.run(&|mut exchange| async move {
            exchange.start(Status::OK, Headers::new(), Some(4)).await?;
            let mut write = Box::pin(exchange.write(b"abcd"));
            poll_fn(|cx| {
                assert!(write.as_mut().poll(cx).is_pending()); // Before the first write.
                assert!(write.as_mut().poll(cx).is_pending()); // After accepting "ab".
                Poll::Ready(())
            })
            .await;
            drop(write);
            if explicit {
                let result = exchange.finish().await;
                assert!(matches!(result, Err(Error::InvalidState(_))), "{result:?}");
                return result;
            }
            Ok(())
        }));
        assert!(output.text().ends_with("\r\n\r\nab"));
        assert!(matches!(result, Err(Error::InvalidState(_))), "{result:?}");
    }
}

#[test]
fn head_write_rejects_a_cancelled_response_head() {
    let (mut script, output) = Script::text(&LAST.replacen("GET", "HEAD", 1));
    script.write_size = 2;
    let connection = ServerConnection::new(Paused(script), ServerConfig::default());
    let result = within(connection.run(&|mut exchange| async move {
        let mut start = Box::pin(exchange.start(Status::OK, Headers::new(), Some(4)));
        poll_fn(|cx| {
            assert!(start.as_mut().poll(cx).is_pending());
            assert!(start.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        drop(start);
        // Distinguish write success from automatic finish detecting poison.
        exchange.write(b"abcd").await?;
        Err(Error::other(
            "write succeeded after the head was interrupted",
        ))
    }));
    assert_eq!(output.bytes(), b"HT");
    assert!(matches!(result, Err(Error::InvalidState(_))), "{result:?}");
}

#[test]
fn cancelling_collection_releases_the_request_but_not_an_outstanding_loan() {
    let (script, output) = Script::text(LAST);
    let monitor = Monitor::new();
    let loan = RefCell::new(None);
    let retain = |exchange| {
        loan.replace(Some(exchange));
        std::future::ready(Ok(()))
    };
    let connection =
        ServerConnection::new(script, ServerConfig::default()).monitor(monitor.clone());
    let mut future = Box::pin(connection.run(&retain));
    within(poll_fn(|cx| {
        assert!(future.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    }));
    assert_eq!(monitor.stats().requests, 1);
    drop(future);
    assert_eq!(monitor.stats().requests, 0);
    assert!(!output.sole_owner());
    drop(loan.take().unwrap());
    assert!(output.sole_owner());
    assert!(output.bytes().is_empty());
}
