//! The accept loop over real sockets.
mod common;
use common::{within, Script, Step};
use ritsu::{
    future::join,
    io::{TcpListener, TcpStream},
    sync::{CancellationToken, Notify},
    Runtime,
};
use ritsu_http::{
    proto::Status, serve, serve_with, Error, Exchange, HandlerStream, Response, ServeConfig,
    ServerConnection,
};
use std::{
    io,
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    time::Duration,
};

fn listen() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

async fn path(mut exchange: Exchange<TcpStream>) -> Result<(), Error> {
    assert!(exchange.peer().is_some());
    if exchange.request().path() == "/panic" {
        panic!("requested");
    }
    let text = exchange.request().path().to_owned();
    exchange.respond(Response::new(Status::OK).body(text)).await
}

/// Send one request that closes the connection and return the response.
async fn fetch(address: SocketAddr, path: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect(address).await?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut text = Vec::new();
    let mut piece = [0; 512];
    loop {
        match stream.read(&mut piece).await? {
            0 => return Ok(String::from_utf8(text).unwrap()),
            n => text.extend_from_slice(&piece[..n]),
        }
    }
}

#[test]
fn many_connections_survive_panics_and_shut_down() {
    let runtime = Runtime::new(2, 64).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    config.max_connections = 4;
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), path);
    server.spawn(serving).ok().unwrap();
    let mut clients = runtime.group();
    for n in 0..24 {
        let client = async move {
            let path = if n % 8 == 0 {
                "/panic".into()
            } else {
                format!("/{n}")
            };
            let text = fetch(address, &path).await.unwrap();
            match n % 8 {
                0 => text.starts_with("HTTP/1.1 500 "),
                _ => text.starts_with("HTTP/1.1 200 ") && text.ends_with(&path),
            }
        };
        clients.spawn(client).ok().unwrap();
    }
    within(async {
        for result in clients.join_all().await {
            assert!(result.unwrap());
        }
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        let report = report.unwrap().unwrap();
        assert_eq!((report.accepted, report.failed, report.aborted), (24, 3, 0));
        assert!(fetch(address, "/").await.is_err());
    });
}

// A client may close its write side and still want its replies, and a full close
// sends the same FIN. So neither ends a handler that waits outside I/O.
// Served by hand inside a handler, a connection has no entry of its own. It
// must not register under the one around it, whose requests it would number.
#[test]
fn a_connection_served_inside_a_handler_takes_no_entry_of_the_one_around_it() {
    let runtime = Runtime::new(2, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    config.grace = Duration::from_millis(10);
    config.cleanup = Duration::from_millis(100);
    let entered = Arc::new(Notify::new());
    let signal = entered.clone();
    let handler = move |exchange: Exchange<TcpStream>| {
        let entered = signal.clone();
        async move {
            if exchange.request().path() == "/inner" {
                let request = b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";
                let (script, output) = Script::new([Step::Data(request.to_vec())]);
                ServerConnection::new(script, Default::default())
                    .peer(exchange.peer().unwrap())
                    .run(&|mut inner| async move { inner.respond(Response::new(Status::OK)).await })
                    .await?;
                assert!(output.text().starts_with("HTTP/1.1 200 "));
                path(exchange).await
            } else {
                entered.notify_one();
                // Blocks past the cleanup, so that the report names it.
                std::thread::sleep(Duration::from_millis(500));
                path(exchange).await
            }
        }
    };
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
    let client = async {
        let mut client = TcpStream::connect(address).await.unwrap();
        let requests =
            "GET /inner HTTP/1.1\r\nHost: a\r\n\r\nGET /block HTTP/1.1\r\nHost: a\r\n\r\n";
        client.write_all(requests.as_bytes()).await.unwrap();
        entered.notified().await;
        stop.cancel();
        client
    };
    let (report, _client) = within(join(serving, client));
    let left: Vec<_> = report
        .unwrap()
        .running_handlers
        .iter()
        .map(|h| h.stream)
        .collect();
    assert_eq!(left, [HandlerStream::Http1(2)]);
}

#[test]
fn a_half_closed_client_gets_the_replies_its_handlers_owe() {
    let runtime = Runtime::new(2, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let entered = Arc::new(AtomicUsize::new(0));
    let seen = entered.clone();
    let release = CancellationToken::new();
    let gate = release.clone();
    let serving = serve(
        listener,
        runtime.spawner(),
        ServeConfig::default(),
        stop.clone(),
        move |exchange| {
            seen.fetch_add(1, Ordering::SeqCst);
            let gate = gate.clone();
            async move {
                gate.cancelled().await;
                path(exchange).await
            }
        },
    );
    let mut server = runtime.join_set();
    server.spawn(serving).ok().unwrap();
    within(async {
        use ritsu::io::AsyncWrite;
        let mut client = TcpStream::connect(address).await.unwrap();
        let requests = "GET /a HTTP/1.1\r\nHost: a\r\n\r\nGET /b HTTP/1.1\r\nHost: a\r\n\r\n";
        client.write_all(requests.as_bytes()).await.unwrap();
        client.close_write().await.unwrap();
        while entered.load(Ordering::SeqCst) == 0 {
            ritsu::time::sleep(Duration::from_millis(1)).await;
        }
        // Time for the FIN to reach the server while the handler waits.
        ritsu::time::sleep(Duration::from_millis(50)).await;
        release.cancel();
        let mut text = Vec::new();
        let mut piece = [0; 512];
        loop {
            match client.read(&mut piece).await.unwrap() {
                0 => break,
                n => text.extend_from_slice(&piece[..n]),
            }
        }
        let text = String::from_utf8(text).unwrap();
        assert!(
            text.contains("\r\n\r\n/a") && text.ends_with("/b"),
            "{text}"
        );
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        assert_eq!(report.unwrap().unwrap().failed, 0);
    });
}

#[test]
fn shutdown_waits_for_a_running_handler_and_closes_idle_peers() {
    let runtime = Runtime::new(2, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let (entered, release) = (Notify::new(), Notify::new());
    let (signal, gate) = (entered.clone(), release.clone());
    let handler = move |mut exchange: Exchange<TcpStream>| {
        let (signal, gate) = (signal.clone(), gate.clone());
        async move {
            signal.notify_one();
            gate.notified().await;
            exchange
                .respond(Response::new(Status::OK).body("late"))
                .await
        }
    };
    let mut server = runtime.join_set();
    let config = ServeConfig::default();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
    server.spawn(serving).ok().unwrap();
    let mut clients = runtime.join_set();
    clients.spawn(fetch(address, "/")).ok().unwrap();
    within(async {
        entered.notified().await;
        let mut idle = TcpStream::connect(address).await.unwrap();
        stop.cancel();
        // Closed by the server, or refused with the listener.
        assert!(matches!(idle.read(&mut [0]).await, Ok(0) | Err(_)));
        release.notify_one();
        let (_, text) = clients.join_next().await.unwrap();
        let text = text.unwrap().unwrap();
        assert!(text.ends_with("late") && text.contains("Connection: close"));
        let (_, report) = server.join_next().await.unwrap();
        assert_eq!(report.unwrap().unwrap().aborted, 0);
    });
}

#[test]
fn setup_failure_or_delay_affects_one_connection() {
    let runtime = Runtime::new(2, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    // Stands in for a handshake that needs one byte from the client.
    let setup = |mut stream: TcpStream| async move {
        let mut byte = [0];
        stream.read_exact(&mut byte).await?;
        match &byte {
            b"+" => Ok(stream),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    };
    let mut config = ServeConfig::default();
    config.setup_timeout = Duration::from_secs(20);
    let mut server = runtime.join_set();
    let serving = serve_with(
        listener,
        runtime.spawner(),
        config,
        stop.clone(),
        setup,
        path,
    );
    server.spawn(serving).ok().unwrap();
    within(async {
        let _silent = TcpStream::connect(address).await.unwrap();
        let refused = fetch(address, "/").await;
        assert!(refused.map_or(true, |text| text.is_empty()));
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"+GET /x HTTP/1.1\r\nHost: a\r\n\r\n")
            .await
            .unwrap();
        let mut start = [0; 12];
        stream.read_exact(&mut start).await.unwrap();
        assert_eq!(&start, b"HTTP/1.1 200");
        stop.cancel();
        let (_, report) = server.join_next().await.unwrap();
        assert_eq!(report.unwrap().unwrap().accepted, 3);
    });
}

#[test]
fn dropping_the_server_cancels_its_connections() {
    let runtime = Runtime::new(1, 16).unwrap();
    let (listener, address) = listen();
    let stop = CancellationToken::new();
    let serving = serve(
        listener,
        runtime.spawner(),
        ServeConfig::default(),
        stop,
        path,
    );
    within(async {
        let mut serving = Box::pin(serving);
        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut start = [0; 12];
        let exchange = async {
            stream
                .write_all(b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n")
                .await?;
            stream.read_exact(&mut start).await
        };
        let mut exchange = Box::pin(exchange);
        std::future::poll_fn(|cx| {
            use std::future::Future;
            assert!(serving.as_mut().poll(cx).is_pending());
            exchange.as_mut().poll(cx)
        })
        .await
        .unwrap();
        drop((serving, exchange));
        // Read the rest of the response, then the end of the stream.
        let mut rest = [0; 256];
        while matches!(stream.read(&mut rest).await, Ok(1..)) {}
    });
}

/// Blocks its thread until the test releases it.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);
impl Gate {
    fn block(&self) {
        let open = self.0 .0.lock().unwrap();
        drop(self.0 .1.wait_while(open, |open| !*open).unwrap());
    }
    fn open(&self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }
}
/// Opens the gate also after a failure, so that the runtime can stop.
struct Opener(Gate);
impl Drop for Opener {
    fn drop(&mut self) {
        self.0.open();
    }
}
struct BlocksOnDrop(Gate);
impl Drop for BlocksOnDrop {
    fn drop(&mut self) {
        self.0.block();
    }
}
struct Counted(Arc<AtomicUsize>);
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[test]
fn a_blocked_thread_does_not_hold_the_server_after_its_deadline() {
    for what in ["/poll", "/drop", "/pool"] {
        // A blocked worker also holds the other tasks assigned to it, so the
        // well-behaved handler gets one of its own.
        let runtime = Runtime::new(4, 16).unwrap();
        let (listener, address) = listen();
        let stop = CancellationToken::new();
        let gate = Gate::default();
        let _opener = Opener(gate.clone());
        let live = Arc::new(AtomicUsize::new(0));
        let entered = Notify::new();
        let (count, signal) = (live.clone(), entered.clone());
        let handler = move |exchange: Exchange<TcpStream>| {
            let (gate, live, entered) = (gate.clone(), count.clone(), signal.clone());
            async move {
                match exchange.request().path() {
                    "/poll" => {
                        entered.notify_one();
                        gate.block();
                    }
                    "/drop" => {
                        let _blocks = BlocksOnDrop(gate);
                        entered.notify_one();
                        std::future::pending::<()>().await;
                    }
                    "/pool" => {
                        entered.notify_one();
                        let _ = ritsu::blocking::spawn(move || gate.block()).await;
                    }
                    _ => {
                        live.fetch_add(1, Ordering::SeqCst);
                        let _live = Counted(live);
                        entered.notify_one();
                        std::future::pending::<()>().await;
                    }
                }
                Ok(())
            }
        };
        let mut config = ServeConfig::default();
        config.grace = Duration::from_millis(50);
        config.cleanup = Duration::from_millis(300);
        // Not on a worker, which a handler could block.
        let serving = serve(listener, runtime.spawner(), config, stop.clone(), handler);
        let client = async {
            let mut stuck = TcpStream::connect(address).await.unwrap();
            let request = format!("GET {what} HTTP/1.1\r\nHost: a\r\n\r\n");
            stuck.write_all(request.as_bytes()).await.unwrap();
            entered.notified().await;
            let mut waits = TcpStream::connect(address).await.unwrap();
            let request = b"GET /wait HTTP/1.1\r\nHost: a\r\n\r\n";
            waits.write_all(request).await.unwrap();
            entered.notified().await;
            assert_eq!(live.load(Ordering::SeqCst), 1);
            stop.cancel();
            (stuck, waits)
        };
        let (report, (stuck, _waits)) = within(join(serving, client));
        let report = report.unwrap();
        assert_eq!((report.accepted, report.aborted), (2, 2), "{what}");
        // The pool thread is not part of the connection.
        let left = match what {
            "/pool" => vec![],
            _ => vec![stuck.local_addr().unwrap()],
        };
        assert_eq!(report.running, left, "{what}");
        assert_eq!(live.load(Ordering::SeqCst), 0, "dropped before the return");
    }
}

#[test]
fn an_early_abort_brings_the_deadline_forward() {
    let runtime = Runtime::new(1, 16).unwrap();
    let (listener, address) = listen();
    let (stop, abort) = (CancellationToken::new(), CancellationToken::new());
    let gate = Gate::default();
    let _opener = Opener(gate.clone());
    let entered = Notify::new();
    let signal = entered.clone();
    let handler = move |_exchange: Exchange<TcpStream>| {
        let (gate, entered) = (gate.clone(), signal.clone());
        async move {
            entered.notify_one();
            gate.block();
            Ok(())
        }
    };
    let mut config = ServeConfig::default();
    config.grace = Duration::MAX;
    config.cleanup = Duration::from_millis(10);
    config.abort = abort.clone();
    let serving = serve(listener, runtime.spawner(), config, stop, handler);
    let client = async {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let request = b"GET / HTTP/1.1\r\nHost: a\r\n\r\n";
        stream.write_all(request).await.unwrap();
        entered.notified().await;
        abort.cancel();
        stream
    };
    let (report, stream) = within(join(serving, client));
    let report = report.unwrap();
    assert_eq!(report.running, [stream.local_addr().unwrap()]);
}
