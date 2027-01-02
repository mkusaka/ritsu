//! The end of a response must survive input the server does not read.
mod common;
use common::within;
use ritsu::{
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream},
    sync::{CancellationToken, Notify},
    time::sleep,
    Runtime,
};
use ritsu_http::Phase;
use ritsu_http::{
    proto::{Headers, Status},
    serve, Error, Exchange, Response, ServeConfig, ServerConfig, ServerConnection,
};
use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

const SIZE: usize = 200_000;
/// Long enough for the server to finish, so that a premature close shows.
/// The tests pass for any value.
const PAUSE: Duration = Duration::from_millis(100);

/// Read slowly until the end of the stream.
async fn read_all(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    let mut piece = [0; 4096];
    loop {
        match stream.read(&mut piece).await? {
            0 => return Ok(all),
            n => all.extend_from_slice(&piece[..n]),
        }
        if all.len() % 5 == 0 {
            sleep(Duration::from_millis(1)).await;
        }
    }
}

fn body(all: &[u8]) -> &[u8] {
    let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    &all[end + 4..]
}

/// Serve one test and require that shutdown stays clean.
fn with_server<H, F, C>(handler: H, client: impl FnOnce(TcpStream, CancellationToken) -> C)
where
    H: Fn(Exchange<TcpStream>) -> F + Send + Sync + 'static,
    F: std::future::Future<Output = Result<(), Error>> + Send + 'static,
    C: std::future::Future<Output = ()>,
{
    let runtime = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    config.connection.drain_timeout = Duration::from_secs(25);
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
    server.spawn(serving).ok().unwrap();
    within(async {
        client(TcpStream::connect(address).await.unwrap(), stop.clone()).await;
        stop.cancel();
        let report = server.join_next().await.unwrap().1.unwrap().unwrap();
        assert_eq!((report.failed, report.aborted), (0, 0));
    });
}

#[test]
fn a_late_pipelined_request_does_not_cut_off_the_last_response() {
    let (entered, release) = (Notify::new(), Notify::new());
    let (signal, gate) = (entered.clone(), release.clone());
    let handler = move |mut exchange: Exchange<TcpStream>| {
        let (signal, gate) = (signal.clone(), gate.clone());
        async move {
            signal.notify_one();
            gate.notified().await;
            let response = Response::new(Status::OK).body(vec![b'x'; SIZE]);
            exchange.respond(response).await
        }
    };
    with_server(handler, |mut stream, _| async move {
        let request = b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";
        stream.write_all(request).await.unwrap();
        entered.notified().await;
        // The server has no reason to read this.
        stream.write_all(request).await.unwrap();
        release.notify_one();
        sleep(PAUSE).await;
        let all = read_all(&mut stream).await.unwrap();
        assert_eq!(body(&all).len(), SIZE);
    });
}

#[test]
fn an_unread_body_does_not_cut_off_a_close_delimited_response() {
    let handler = |mut exchange: Exchange<TcpStream>| async move {
        exchange.start(Status::OK, Headers::new(), None).await?;
        exchange.write(&[b'x'; SIZE]).await
    };
    with_server(handler, |mut stream, _| async move {
        let head = "POST / HTTP/1.0\r\nContent-Length: 50000\r\n\r\n";
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(&[b'y'; 50_000]).await.unwrap();
        sleep(PAUSE).await;
        let all = read_all(&mut stream).await.unwrap();
        assert_eq!(body(&all).len(), SIZE);
    });
}

#[test]
fn shutdown_of_an_idle_connection_keeps_its_last_response() {
    let handler = |mut exchange: Exchange<TcpStream>| async move {
        let response = Response::new(Status::OK).body(vec![b'x'; 50_000]);
        exchange.respond(response).await
    };
    with_server(handler, |mut stream, stop| async move {
        let request = b"GET / HTTP/1.1\r\nHost: a\r\n\r\n";
        stream.write_all(request).await.unwrap();
        sleep(PAUSE).await;
        stop.cancel();
        sleep(PAUSE).await;
        // Crosses the close on its way.
        stream.write_all(request).await.unwrap();
        sleep(PAUSE).await;
        let all = read_all(&mut stream).await.unwrap();
        // The second request is answered or not, but nothing is torn.
        assert!(body(&all).len() >= 50_000);
    });
}

/// Records calls. Written bytes become visible only after a flush.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<(Vec<u8>, String)>>);
struct Buffered {
    input: Vec<u8>,
    pending: Vec<u8>,
    log: Log,
    half_close: bool,
}
impl AsyncRead for Buffered {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let count = self.input.len().min(dst.len());
        dst[..count].copy_from_slice(&self.input[..count]);
        self.input.drain(..count);
        if count == 0 {
            self.log.0.lock().unwrap().1.push('E');
        }
        Ok(count)
    }
}
impl AsyncWrite for Buffered {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(src);
        Ok(src.len())
    }
    async fn flush(&mut self) -> io::Result<()> {
        let mut log = self.log.0.lock().unwrap();
        log.0.append(&mut self.pending);
        Ok(())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        if !self.half_close {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.flush().await?;
        self.log.0.lock().unwrap().1.push('C');
        Ok(())
    }
}

const TWO_HEADS: &[u8] =
    b"GET /first HTTP/1.1\r\nHost: a\r\n\r\nGET /second HTTP/1.1\r\nHost: a\r\n\r\n";

#[test]
fn a_finished_reply_is_visible_before_the_next_handler_is_called() {
    let log = Log::default();
    let stream = Buffered {
        input: TWO_HEADS.to_vec(),
        pending: Vec::new(),
        log: log.clone(),
        half_close: true,
    };
    let entered = std::cell::Cell::new(false);
    let handler = |mut exchange: Exchange<Buffered>| {
        let second = exchange.request().target.as_str() == "/second";
        if second {
            let log = log.0.lock().unwrap();
            entered.set(log.0.ends_with(b"\r\n\r\nfirst"));
        }
        async move {
            if second {
                std::future::pending().await
            } else {
                exchange
                    .respond(Response::new(Status::OK).body("first"))
                    .await
            }
        }
    };
    let connection = ServerConnection::new(stream, ServerConfig::default());
    within(async {
        let mut serving = std::pin::pin!(connection.run(&handler));
        std::future::poll_fn(|cx| {
            use std::future::Future;
            assert!(serving.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
    });
    assert!(
        entered.get(),
        "second handler did not see the flushed reply"
    );
}

#[test]
fn a_stalled_write_or_flush_never_admits_the_next_handler() {
    struct Stalled(Buffered, bool);
    impl AsyncRead for Stalled {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            self.0.read(dst).await
        }
    }
    impl AsyncWrite for Stalled {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            if self.1 {
                std::future::pending().await
            } else {
                self.0.write(src).await
            }
        }
        async fn flush(&mut self) -> io::Result<()> {
            std::future::pending().await
        }
    }
    for stall_write in [false, true] {
        let log = Log::default();
        let stream = Buffered {
            input: TWO_HEADS.to_vec(),
            pending: Vec::new(),
            log: log.clone(),
            half_close: true,
        };
        let mut config = ServerConfig::default();
        config.write_timeout = Duration::ZERO;
        let connection = ServerConnection::new(Stalled(stream, stall_write), config);
        let result = within(connection.run(&|mut exchange| async move {
            assert_eq!(exchange.request().target.as_str(), "/first");
            exchange.respond(Response::new(Status::OK)).await
        }));
        assert!(matches!(result, Err(Error::Timeout(Phase::Write))));
        assert!(log.0.lock().unwrap().0.is_empty());
    }
}

#[test]
fn complete_output_is_flushed_and_closed_but_a_truncated_one_is_not() {
    let run = |half_close: bool, fail: bool, input: &str| {
        let log = Log::default();
        let stream = Buffered {
            input: input.into(),
            pending: Vec::new(),
            log: log.clone(),
            half_close,
        };
        let handler = |mut exchange: Exchange<Buffered>| async move {
            exchange.start(Status::OK, Headers::new(), None).await?;
            exchange.write(b"part").await?;
            match fail {
                true => Err(Error::other("midway")),
                false => Ok(()),
            }
        };
        let connection = ServerConnection::new(stream, ServerConfig::default());
        assert_eq!(within(connection.run(&handler)).is_err(), fail);
        let (bytes, calls) = log.0.lock().unwrap().clone();
        assert!(String::from_utf8(bytes).unwrap().contains("part"));
        calls
    };
    // C is a half close and E a read at the end of the input.
    let old = "GET / HTTP/1.0\r\n\r\n";
    assert_eq!(run(true, false, old), "CE");
    assert_eq!(run(true, true, old), "");
    // Without a half close, only the drop can end this response.
    assert_eq!(run(false, false, old), "");
    let unread = "GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\nGET";
    assert_eq!(run(false, false, unread), "E");
    assert_eq!(run(true, false, unread), "CE");
}

#[test]
fn a_long_idle_client_does_not_delay_shutdown() {
    let handler = |mut exchange: Exchange<TcpStream>| async move {
        exchange.respond(Response::new(Status::OK).body("ok")).await
    };
    let runtime = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    // Without the fix each idle client costs this much.
    config.connection.drain_timeout = Duration::from_secs(5);
    config.grace = Duration::from_secs(60);
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
    let server = runtime.spawn(serving).unwrap();
    within(async {
        // One that never asked for anything and one that got an answer.
        let mut silent = TcpStream::connect(address).await.unwrap();
        let mut served = TcpStream::connect(address).await.unwrap();
        let request = b"GET / HTTP/1.1\r\nHost: a\r\n\r\n";
        served.write_all(request).await.unwrap();
        served.read_exact(&mut [0; 12]).await.unwrap();
        sleep(Duration::from_secs(6)).await;
        let start = std::time::Instant::now();
        stop.cancel();
        assert_eq!(server.await.unwrap().unwrap().aborted, 0);
        // The clients are still open, so only a missing wait explains this.
        assert!(start.elapsed() < Duration::from_secs(4));
        assert_eq!(read_all(&mut silent).await.unwrap(), b"");
        assert!(read_all(&mut served).await.unwrap().ends_with(b"ok"));
    });
}

#[test]
fn a_request_that_arrived_before_shutdown_is_answered() {
    let handler = |mut exchange: Exchange<TcpStream>| async move {
        exchange.respond(Response::new(Status::OK).body("ok")).await
    };
    // Never polled between the arrival and the shutdown.
    for spent in [0, 63, 64] {
        within(async {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            let token = CancellationToken::new();
            let connection =
                ServerConnection::new(stream, ServerConfig::default()).shutdown(token.clone());
            let mut running = Box::pin(connection.run(&handler));
            let pending = std::future::poll_fn(|cx| {
                use std::future::Future;
                std::task::Poll::Ready(running.as_mut().poll(cx).is_pending())
            });
            assert!(pending.await);
            let request = b"GET / HTTP/1.1\r\nHost: a\r\n\r\n";
            client.write_all(request).await.unwrap();
            // Loopback delivers without the help of either side.
            sleep(Duration::from_millis(20)).await;
            token.cancel();
            ritsu::coop::yield_now().await;
            for _ in 0..spent {
                ritsu::coop::checkpoint().await;
            }
            let reading = async {
                let all = read_all(&mut client).await.unwrap();
                assert!(all.ends_with(b"Connection: close\r\nContent-Length: 2\r\n\r\nok"));
                drop(client);
            };
            let (result, ()) = ritsu::future::join(running, reading).await;
            result.unwrap();
        });
    }
}
