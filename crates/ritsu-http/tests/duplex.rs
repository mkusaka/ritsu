//! Requests and responses that overlap in time.
mod common;
use common::{pipe, within, End, Script, Step};
use ritsu::{
    channel,
    io::{AsyncRead, TcpListener, TcpStream},
    stream,
    sync::CancellationToken,
    LocalExecutor, Runtime,
};
use ritsu_http::Phase;
use ritsu_http::{
    proto::{Headers, Method, Status},
    serve, Body, Client, ClientConfig, ClientConnection, ConnectionConfig, Error, Exchange,
    Response, ServeConfig, ServerConfig, ServerConnection, TcpConnector,
};
use std::time::Duration;

fn host() -> Headers {
    Headers::from_pairs([("Host", "a")]).unwrap()
}

fn pieces(list: &[&str]) -> Body {
    let list: Vec<_> = list
        .iter()
        .map(|text| Ok(text.as_bytes().to_vec()))
        .collect();
    Body::stream(None, stream::iter(list))
}

/// Echo each piece at once, so both directions stay full.
async fn echo<S: AsyncRead + ritsu::io::AsyncWrite>(
    mut exchange: Exchange<S>,
) -> Result<(), Error> {
    exchange.start(Status::OK, Headers::new(), None).await?;
    let mut piece = [0; 4096];
    loop {
        match exchange.read(&mut piece).await? {
            0 => return Ok(()),
            n => exchange.write(&piece[..n]).await?,
        }
    }
}

#[test]
fn an_echo_larger_than_every_buffer_does_not_stall() {
    let body: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
    for capacity in [1000, 5000] {
        let (near, far) = pipe(capacity);
        let executor = LocalExecutor::new();
        let server = ServerConnection::new(far, ServerConfig::default());
        let _server = executor.spawn_local(async move { server.run(&echo::<End>).await });
        let run = async {
            let mut c = ClientConnection::new(near, ConnectionConfig::default());
            for streamed in [false, true] {
                let sent = match streamed {
                    false => Body::from(body.clone()),
                    true => {
                        let list: Vec<_> = body.chunks(7000).map(|p| Ok(p.to_vec())).collect();
                        Body::stream(Some(body.len() as u64), stream::iter(list))
                    }
                };
                let head = c.send(&Method::Post, "/", &host(), sent).await.unwrap();
                assert_eq!(head.status, Status::OK);
                assert!(c.read_to_end(1 << 20).await.unwrap() == body);
                assert!(c.is_reusable());
            }
        };
        let limit = Duration::from_secs(30);
        executor
            .run_until(ritsu::time::timeout(limit, run))
            .expect("both sides stalled");
    }
}

#[test]
fn a_response_can_drive_its_own_request() {
    // Each piece is produced only after the previous one came back.
    let (near, far) = pipe(64);
    let executor = LocalExecutor::new();
    let server = ServerConnection::new(far, ServerConfig::default());
    let _server = executor.spawn_local(async move { server.run(&echo::<End>).await });
    let run = async {
        let (tx, rx) = channel::bounded(1);
        let mut c = ClientConnection::new(near, ConnectionConfig::default());
        let body = Body::stream(None, stream::from_receiver(rx));
        c.send(&Method::Post, "/", &host(), body).await.unwrap();
        for text in ["one", "two", "three"] {
            assert!(tx.send(Ok(text.into())).await.is_ok());
            let mut back = [0; 8];
            let mut got = 0;
            while got < text.len() {
                got += c.read(&mut back[got..]).await.unwrap();
            }
            assert_eq!(&back[..got], text.as_bytes());
        }
        drop(tx);
        assert_eq!(c.read(&mut [0; 8]).await.unwrap(), 0);
        assert!(c.is_reusable());
    };
    executor
        .run_until(ritsu::time::timeout(Duration::from_secs(30), run))
        .expect("test timed out");
}

const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

#[test]
fn streamed_bodies_are_framed_and_checked() {
    let send = |body: Body| {
        let (script, output) = Script::new([Step::After("\r\n\r\n", OK.into()), Step::Stall]);
        let result = within(async {
            let mut c = ClientConnection::new(script, ConnectionConfig::default());
            c.send(&Method::Get, "/", &host(), body).await?;
            c.read_to_end(9).await?;
            c.finish_request().await?;
            assert!(c.is_reusable());
            Ok::<_, Error>(())
        });
        (
            result,
            output.text().split_once("\r\n\r\n").unwrap().1.to_owned(),
        )
    };
    let (result, sent) = send(pieces(&["ab", "", "c"]));
    result.unwrap();
    assert_eq!(sent, "2\r\nab\r\n1\r\nc\r\n0\r\n\r\n");
    let fixed = |length, list: &[&str]| {
        let list: Vec<_> = list
            .iter()
            .map(|text| Ok(text.as_bytes().to_vec()))
            .collect();
        send(Body::stream(Some(length), stream::iter(list)))
    };
    assert_eq!(fixed(3, &["ab", "c"]).1, "abc");
    assert_eq!(fixed(0, &[]).1, "");
    assert!(matches!(fixed(3, &["ab"]).0, Err(Error::InvalidState(_))));
    assert!(matches!(fixed(1, &["ab"]).0, Err(Error::InvalidState(_))));
    let failing = stream::iter([Ok(b"ab".to_vec()), Err(Error::other("source"))]);
    let (result, sent) = send(Body::stream(None, failing));
    assert!(matches!(result, Err(Error::Other(_))));
    assert!(!sent.contains("0\r\n"));
}

#[test]
fn a_failed_upload_never_completes_later() {
    // The source goes on after each failure. Nothing of that may be sent.
    let failed = || Err(Error::other("source"));
    let text = |text: &str| Ok(text.as_bytes().to_vec());
    for (length, list) in [
        (None, vec![text("ab"), failed(), text("c")]),
        (Some(3), vec![text("ab"), failed(), text("c")]),
        (Some(3), vec![text("ab"), text("cd"), text("e")]),
    ] {
        let (script, output) = Script::new([Step::After("\r\n\r\n", OK.into()), Step::Stall]);
        within(async {
            let mut c = ClientConnection::new(script, ConnectionConfig::default());
            let body = Body::stream(length, stream::iter(list));
            c.send(&Method::Post, "/", &host(), body).await.unwrap();
            assert_eq!(c.read_to_end(9).await.unwrap(), b"ok");
            for _ in 0..3 {
                assert!(c.finish_request().await.is_err(), "{length:?}");
            }
            assert!(!c.is_reusable());
        });
        let sent = output.text().split_once("\r\n\r\n").unwrap().1.to_owned();
        assert_eq!(
            sent,
            if length.is_some() {
                "ab"
            } else {
                "2\r\nab\r\n"
            }
        );
    }
}

#[test]
fn a_refused_upload_never_counts_as_sent() {
    let (near, mut far) = pipe(100);
    within(async {
        let mut c = ClientConnection::new(near, ConnectionConfig::default());
        let mut reply = ritsu::io::Transfer::new(OK.as_bytes());
        reply.write_all(&mut far).await.unwrap();
        let body = vec![0; 1000];
        c.send(&Method::Post, "/", &host(), body).await.unwrap();
        assert_eq!(c.read_to_end(9).await.unwrap(), b"ok");
        drop(far);
        for _ in 0..3 {
            assert!(matches!(c.finish_request().await, Err(Error::Io(_))));
        }
    });
}

#[test]
fn an_early_response_leaves_the_request_unfinished_until_asked() {
    let (tx, rx) = channel::bounded(1);
    let (script, output) = Script::new([Step::After("\r\n\r\n", OK.into()), Step::Stall]);
    within(async {
        let mut c = ClientConnection::new(script, ConnectionConfig::default());
        let body = Body::stream(None, stream::from_receiver(rx));
        c.send(&Method::Post, "/", &host(), body).await.unwrap();
        assert!(c.finish_request().await.is_err());
        assert_eq!(c.read_to_end(9).await.unwrap(), b"ok");
        assert!(!c.is_reusable());
        // A cancelled attempt keeps the rest.
        let short = Duration::from_millis(5);
        assert!(ritsu::time::timeout(short, c.finish_request())
            .await
            .is_err());
        assert!(tx.send(Ok(b"late".to_vec())).await.is_ok());
        drop(tx);
        c.finish_request().await.unwrap();
        assert!(c.is_reusable());
    });
    assert!(output.text().ends_with("\r\n\r\n4\r\nlate\r\n0\r\n\r\n"));
}

#[test]
fn an_upload_can_finish_after_the_peer_half_closes() {
    use ritsu::io::{AsyncWrite, Transfer};

    for reply in [OK, "HTTP/1.1 200 OK\r\n\r\nok"] {
        let (near, mut far) = pipe(256);
        within(async {
            Transfer::new(reply.as_bytes())
                .write_all(&mut far)
                .await
                .unwrap();
            far.close_write().await.unwrap();

            let (tx, rx) = channel::bounded(1);
            let mut c = ClientConnection::new(near, ConnectionConfig::default());
            let body = Body::stream(None, stream::from_receiver(rx));
            c.send(&Method::Post, "/", &host(), body).await.unwrap();
            assert_eq!(c.read_to_end(2).await.unwrap(), b"ok");
            tx.send(Ok(b"late".to_vec())).await.unwrap();
            drop(tx);
            c.finish_request().await.unwrap();
            drop(c);

            let mut sent = Vec::new();
            while far.read_append(&mut sent, 256).await.unwrap() != 0 {}
            assert!(sent.ends_with(b"\r\n\r\n4\r\nlate\r\n0\r\n\r\n"));
        });
    }
}

#[test]
fn a_refusal_is_readable_after_the_server_stops_reading() {
    let (near, mut far) = pipe(2000);
    let executor = LocalExecutor::new();
    let _server = executor.spawn_local(async move {
        let mut piece = [0; 100];
        far.read(&mut piece).await.unwrap();
        let mut reply = ritsu::io::Transfer::new(OK.as_bytes());
        reply.write_all(&mut far).await.unwrap();
        // Closing also discards the unread part of the request.
    });
    let run = async {
        let mut c = ClientConnection::new(near, ConnectionConfig::default());
        let body = vec![0; 100_000];
        c.send(&Method::Post, "/", &host(), body).await.unwrap();
        assert_eq!(c.read_to_end(9).await.unwrap(), b"ok");
        assert!(!c.is_reusable());
    };
    executor
        .run_until(ritsu::time::timeout(Duration::from_secs(30), run))
        .expect("test timed out");
}

#[test]
fn response_timeout_starts_after_the_request_is_flushed() {
    use ritsu::{io::AsyncWrite, time::Timer};
    use std::{io, time::Instant};

    struct Buffered {
        ready: Option<Instant>,
        reply: Script,
        flushed: bool,
    }
    impl AsyncRead for Buffered {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            if !self.flushed {
                std::future::pending::<()>().await;
            }
            self.reply.read(dst).await
        }
    }
    impl AsyncWrite for Buffered {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            Ok(src.len())
        }
        async fn flush(&mut self) -> io::Result<()> {
            let ready = *self
                .ready
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(80));
            Timer::at(ready).await;
            self.flushed = true;
            Ok(())
        }
    }

    let mut config = ConnectionConfig::default();
    config.response_timeout = Duration::from_millis(20);
    let (reply, _) = Script::new([Step::Pause(Duration::from_millis(2)), Step::Data(OK.into())]);
    within(async {
        let mut c = ClientConnection::new(
            Buffered {
                ready: None,
                reply,
                flushed: false,
            },
            config,
        );
        let head = c
            .send(&Method::Get, "/", &host(), Body::empty())
            .await
            .unwrap();
        assert_eq!(head.status, Status::OK);
    });
}

#[test]
fn blocked_writes_time_out_but_a_slow_source_does_not() {
    let mut config = ConnectionConfig::default();
    config.write_stall_timeout = Duration::from_millis(20);
    config.response_timeout = Duration::from_millis(20);
    within(async {
        let (near, _far) = pipe(100);
        let mut c = ClientConnection::new(near, config.clone());
        let result = c.send(&Method::Post, "/", &host(), vec![0; 1000]).await;
        assert!(matches!(result, Err(Error::Timeout(Phase::Write))));

        let (script, _) = Script::new([Step::After("slow", OK.into())]);
        let mut c = ClientConnection::new(script, config);
        let source = stream::unfold(0, |n| async move {
            ritsu::time::sleep(Duration::from_millis(100)).await;
            (n == 0).then(|| (Ok(b"slow".to_vec()), 1))
        });
        let body = Body::stream(None, source);
        c.send(&Method::Post, "/", &host(), body).await.unwrap();
    });
}

#[test]
fn streamed_requests_reuse_a_pooled_connection() {
    async fn collect(mut exchange: Exchange<TcpStream>) -> Result<(), Error> {
        exchange.read_to_end(1 << 20).await?;
        exchange.respond(Response::new(Status::OK).body("ok")).await
    }
    let runtime = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let config = ServeConfig::default();
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), collect);
    server.spawn(serving).ok().unwrap();
    within(async {
        let client = Client::new(TcpConnector::new(), ClientConfig::default());
        for _ in 0..3 {
            let mut response = client
                .request(Method::Put, &base, Headers::new(), pieces(&["a", "b"]))
                .await
                .unwrap();
            assert_eq!(response.read_to_end(9).await.unwrap(), b"ok");
        }
        assert_eq!(client.idle_connections(), 1);
        client.close_idle();
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        assert_eq!(report.unwrap().unwrap().accepted, 1);
    });
}

#[test]
fn a_stalled_upload_looks_for_an_early_response_before_failing() {
    use ritsu::coop::{checkpoint, yield_now, DEFAULT_BUDGET};
    let mut config = ConnectionConfig::default();
    config.write_stall_timeout = Duration::ZERO;
    within(async {
        for spent in 0..=DEFAULT_BUDGET {
            let (mut script, _) = Script::text(OK);
            script.write_size = 0;
            let mut c = ClientConnection::new(script, config.clone());
            yield_now().await;
            for _ in 0..spent {
                checkpoint().await;
            }
            let head = c.send(&Method::Post, "/", &host(), vec![0; 99]).await;
            assert_eq!(head.unwrap().status, Status::OK, "{spent}");
            assert_eq!(c.read_to_end(9).await.unwrap(), b"ok");
            assert!(!c.is_reusable());
        }
    });
}

#[test]
fn interrupted_output_does_not_restart_the_write_timeout() {
    use ritsu::io::AsyncWrite;
    use std::{io, time::Instant};

    struct Interrupted {
        flush: bool,
        until: Instant,
    }
    impl Interrupted {
        fn check(&self, flush: bool) -> io::Result<()> {
            match self.flush == flush && Instant::now() < self.until {
                true => Err(io::ErrorKind::Interrupted.into()),
                false => Ok(()),
            }
        }
    }
    impl AsyncRead for Interrupted {
        async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
            std::future::pending().await
        }
    }
    impl AsyncWrite for Interrupted {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            self.check(false).map(|()| src.len())
        }
        async fn flush(&mut self) -> io::Result<()> {
            self.check(true)
        }
    }

    let mut config = ConnectionConfig::default();
    config.write_stall_timeout = Duration::from_millis(20);
    config.response_timeout = Duration::from_millis(20);
    for flush in [false, true] {
        let until = Instant::now() + Duration::from_millis(300);
        let result = within(async {
            ClientConnection::new(Interrupted { flush, until }, config.clone())
                .send(&Method::Get, "/", &host(), Body::empty())
                .await
        });
        assert!(
            matches!(result, Err(Error::Timeout(Phase::Write))),
            "{flush}: {result:?}"
        );
    }
}

/// Poll once, then stay away for this long before going on.
async fn late<T>(call: impl std::future::Future<Output = T>, away: Duration) -> T {
    let mut call = std::pin::pin!(call);
    let waits = std::future::poll_fn(|cx| std::task::Poll::Ready(call.as_mut().poll(cx)));
    assert!(waits.await.is_pending());
    ritsu::time::sleep(away).await;
    call.await
}

#[test]
fn a_ready_response_can_win_the_expiry_poll_but_not_a_later_turn() {
    let mut config = ConnectionConfig::default();
    config.response_timeout = Duration::from_millis(10);
    for count in [0, 1, 2, 1000] {
        let interrupts = std::iter::repeat_with(|| Step::Interrupt).take(count);
        let steps = [Step::Pause(Duration::from_millis(2))]
            .into_iter()
            .chain(interrupts)
            .chain([Step::Data(OK.into())]);
        within(async {
            let mut c = ClientConnection::new(Script::new(steps).0, config.clone());
            let host = host();
            let send = c.send(&Method::Get, "/", &host, Body::empty());
            let head = late(send, Duration::from_millis(30)).await;
            if count == 1000 {
                assert!(
                    matches!(head, Err(Error::Timeout(Phase::ResponseHead))),
                    "{head:?}"
                );
            } else {
                assert!(
                    matches!(head, Ok(ref h) if h.status == Status::OK),
                    "{count}: {head:?}"
                );
            }
        });
    }
}

#[test]
fn an_already_available_response_wins_despite_one_interrupted_read() {
    use ritsu::io::AsyncWrite;
    use std::{future::pending, io};

    struct HeadOnly(Script, bool);
    impl AsyncRead for HeadOnly {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            self.0.read(dst).await
        }
    }
    impl AsyncWrite for HeadOnly {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            if std::mem::replace(&mut self.1, true) {
                return pending().await;
            }
            self.0.write(src).await
        }
    }

    within(async {
        let mut config = ConnectionConfig::default();
        config.write_stall_timeout = Duration::ZERO;
        for interruptions in [0, 1, 2, 4] {
            let (stream, output) = Script::new(
                [Step::Miss] // The peer has not replied on the probe after the head write.
                    .into_iter()
                    .chain((0..interruptions).map(|_| Step::Interrupt))
                    .chain([Step::After("\r\n\r\n", OK.into())]),
            );
            let mut client = ClientConnection::new(HeadOnly(stream, false), config.clone());
            let head = client
                .send(&Method::Post, "/", &host(), vec![b'x'; 16 * 1024])
                .await;
            let sent = output.text();
            assert!(sent.contains("Content-Length: 16384\r\n") && sent.ends_with("\r\n\r\n"));
            if interruptions >= 2 {
                assert!(
                    matches!(head, Err(Error::Timeout(Phase::Write))),
                    "{head:?}"
                );
            } else {
                assert!(
                    matches!(head, Ok(ref h) if h.status == Status::OK),
                    "{interruptions}: {head:?}"
                );
            }
            assert!(output.reads() <= 3);
        }
    });
}

#[test]
fn an_expired_write_gets_only_one_budget_to_get_past_interruptions() {
    use ritsu::io::AsyncWrite;
    use std::{io, time::Instant};

    /// Takes output from some moment on, but interrupts the first calls after it.
    struct Opens {
        at: Instant,
        interrupts: usize,
        reply: Script,
        written: bool,
    }
    impl AsyncRead for Opens {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            if !self.written {
                std::future::pending::<()>().await;
            }
            self.reply.read(dst).await
        }
    }
    impl AsyncWrite for Opens {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            ritsu::time::Timer::at(self.at).await;
            if self.interrupts > 0 {
                self.interrupts -= 1;
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.written = true;
            Ok(src.len())
        }
    }

    let mut config = ConnectionConfig::default();
    config.write_stall_timeout = Duration::from_millis(10);
    for interrupts in [0, 1, 2, 3, 50, 1000] {
        within(async {
            let stream = Opens {
                at: Instant::now() + Duration::from_millis(15),
                interrupts,
                reply: Script::text(OK).0,
                written: false,
            };
            let mut c = ClientConnection::new(stream, config.clone());
            let host = host();
            let send = c.send(&Method::Get, "/", &host, Body::empty());
            let head = late(send, Duration::from_millis(30)).await;
            if interrupts == 1000 {
                assert!(
                    matches!(head, Err(Error::Timeout(Phase::Write))),
                    "{head:?}"
                );
            } else {
                assert!(
                    matches!(head, Ok(ref h) if h.status == Status::OK),
                    "{interrupts}: {head:?}"
                );
            }
        });
    }
}
