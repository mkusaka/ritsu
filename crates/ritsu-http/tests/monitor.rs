//! Observing a server from outside.
mod common;
use common::within;
use ritsu::{
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream},
    sync::{CancellationToken, Notify},
    Runtime,
};
use ritsu_http::{
    proto::{ParseError, Status},
    serve_with, Error, Event, Events, Exchange, Monitor, Response, ServeConfig, ServeReport, Stage,
};
use std::{io, net::SocketAddr, time::Duration};

#[test]
fn request_setup_panic_is_a_setup_failure() {
    use ritsu_http_replay::{requests::serve_requests, Error, Event, Monitor, ServeConfig, Stage};

    let runtime = Runtime::new(2, 64).unwrap();
    for on_call in [true, false] {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let address = listener.local_addr().unwrap();
        let (monitor, mut events) = Monitor::with_events(1);
        let mut config = ServeConfig::default();
        config.monitor = monitor.clone();
        let stop = CancellationToken::new();
        let serving = serve_requests::<_, _, TcpStream, _, _>(
            listener,
            runtime.spawner(),
            config,
            stop.clone(),
            move |_| {
                assert!(!on_call, "setup call");
                async { panic!("setup poll") }
            },
            |_| async { unreachable!() },
        );
        let task = runtime.spawn(serving).unwrap();
        within(async {
            let client = TcpStream::connect(address).await.unwrap();
            let event = events.recv().await.unwrap();
            stop.cancel();
            let report = task.await.unwrap().unwrap();
            match event {
                Event::Failed {
                    peer,
                    stage: Stage::Setup,
                    error: Error::Io(_),
                } => {
                    assert_eq!(peer, client.local_addr().unwrap());
                }
                other => panic!(
                    "{other:?}, failed={}, aborted={}",
                    report.failed, report.aborted
                ),
            }
            assert_eq!((report.accepted, report.failed, report.aborted), (1, 1, 0));
            assert_eq!(monitor.stats().failed, 1);
        });
    }
}

struct Server {
    runtime: Runtime,
    address: SocketAddr,
    monitor: Monitor,
    events: Events,
    stop: CancellationToken,
    /// Lets handlers of /wait finish.
    release: Notify,
    task: ritsu::runtime::RemoteTask<io::Result<ServeReport>>,
}

async fn answer(mut exchange: Exchange<TcpStream>, release: Notify) -> Result<(), Error> {
    match exchange.request().path() {
        "/panic" => panic!("requested"),
        "/fail" => return Err(Error::other("requested")),
        "/wait" => release.notified().await,
        "/forever" => std::future::pending().await,
        "/large" => {
            let huge = Response::new(Status::OK).body(vec![0; 64 << 20]);
            return exchange.respond(huge).await;
        }
        "/ignore" => return exchange.respond(Response::new(Status::OK)).await,
        _ => (),
    }
    exchange.read_to_end(10).await?;
    exchange.respond(Response::new(Status::OK)).await
}

fn start(capacity: usize, change: impl FnOnce(&mut ServeConfig)) -> Server {
    let runtime = Runtime::new(2, 64).unwrap();
    let (monitor, events) = Monitor::with_events(capacity);
    let mut config = ServeConfig::default();
    config.monitor = monitor.clone();
    change(&mut config);
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, release) = (CancellationToken::new(), Notify::new());
    // The first byte stands for a handshake.
    let setup = |mut stream: TcpStream| async move {
        let mut byte = [0];
        stream.read_exact(&mut byte).await?;
        match byte[0] {
            b'+' => Ok(stream),
            b'!' => panic!("requested"),
            _ => Err(io::Error::other("handshake")),
        }
    };
    let gate = release.clone();
    let handler = move |exchange| answer(exchange, gate.clone());
    let serving = serve_with(
        listener,
        runtime.spawner(),
        config,
        stop.clone(),
        setup,
        handler,
    );
    let task = runtime.spawn(serving).unwrap();
    Server {
        runtime,
        address,
        monitor,
        events,
        stop,
        release,
        task,
    }
}

impl Server {
    async fn send(&self, text: &str) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        AsyncWrite::flush(&mut stream).await.unwrap();
        stream.write_all(text.as_bytes()).await.unwrap();
        stream
    }
    /// The next failure must come from this client.
    async fn failure(&mut self, stream: &TcpStream) -> (Stage, Error) {
        match self.events.recv().await.unwrap() {
            Event::Failed { peer, stage, error } => {
                assert_eq!(peer, stream.local_addr().unwrap());
                (stage, error)
            }
            other => panic!("{other:?}"),
        }
    }
    async fn stop(self) -> ServeReport {
        self.stop.cancel();
        let report = self.task.await.unwrap().unwrap();
        assert_eq!(self.monitor.stats().connections, 0);
        assert_eq!(self.monitor.stats().requests, 0);
        drop(self.runtime);
        report
    }
}

fn get(path: &str) -> String {
    format!("+GET {path} HTTP/1.1\r\nHost: a\r\n\r\n")
}

/// Wait until the counters look like this.
async fn until(monitor: &Monitor, connections: usize, requests: usize) {
    loop {
        let stats = monitor.stats();
        if (stats.connections, stats.requests) == (connections, requests) {
            return;
        }
        ritsu::time::sleep(Duration::from_millis(1)).await;
    }
}

#[test]
fn every_failure_names_its_client_stage_and_reason() {
    let mut server = start(64, |config| {
        config.connection.header_timeout = Duration::from_millis(50);
        config.connection.write_timeout = Duration::from_millis(50);
        config.connection.drain_timeout = Duration::from_millis(50);
    });
    let post = |rest: &str| format!("+POST / HTTP/1.1\r\nHost: a\r\n{rest}");
    within(async {
        let client = server.send("-").await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!((stage, error), (Stage::Setup, Error::Io(_))));

        let client = server.send("!").await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!((stage, error), (Stage::Setup, Error::Io(_))));

        let client = server.send("+GET\r\n\r\n").await;
        let (stage, error) = server.failure(&client).await;
        let expected = ParseError::InvalidRequestLine;
        assert!(matches!((stage, error), (Stage::Head, Error::Parse(e)) if e == expected));

        let client = server.send("+GET / HT").await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!((stage, error), (Stage::Head, Error::Timeout(_))));

        let connect = "+CONNECT a:1 HTTP/1.1\r\nHost: a:1\r\n\r\n";
        let client = server.send(connect).await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!(
            (stage, error),
            (Stage::Head, Error::Unsupported(_))
        ));

        let client = server.send(&post("Content-Length: 11\r\n\r\n")).await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!((stage, error), (Stage::Body, Error::BodyTooLarge)));

        // The handler answers without looking at the malformed body.
        let chunk = post("Transfer-Encoding: chunked\r\n\r\nx\r\n");
        let client = server.send(&chunk.replace("POST /", "POST /ignore")).await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!((stage, error), (Stage::Body, Error::Parse(_))));

        let client = server.send(&get("/panic")).await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!(
            (stage, error),
            (Stage::Handler, Error::HandlerPanicked)
        ));

        let client = server.send(&get("/fail")).await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!((stage, error), (Stage::Handler, Error::Other(_))));

        // Never reads its response.
        let client = server.send(&get("/large")).await;
        let (stage, error) = server.failure(&client).await;
        assert!(matches!(
            (stage, error),
            (Stage::Response, Error::Timeout(_))
        ));

        // Ordinary ends are not events.
        let mut client = server.send(&get("/")).await;
        client.read_exact(&mut [0; 12]).await.unwrap();
        drop(client);
        until(&server.monitor, 0, 0).await;
        assert!(server.events.try_recv().is_none());
        let stats = server.monitor.stats();
        assert_eq!((stats.failed, stats.total_connections), (10, 11));
        assert_eq!((stats.total_requests, stats.lost_events), (6, 0));
        assert_eq!(server.stop().await.failed, 10);
    });
}

#[test]
fn live_counts_follow_connections_and_requests() {
    let mut server = start(8, |config| {
        config.grace = Duration::from_millis(50);
    });
    within(async {
        // One in the setup function, one idle and one in its handler.
        let _setup = TcpStream::connect(server.address).await.unwrap();
        let mut idle = server.send(&get("/")).await;
        idle.read_exact(&mut [0; 12]).await.unwrap();
        let mut busy = server.send(&get("/wait")).await;
        until(&server.monitor, 3, 1).await;
        drop(idle);
        until(&server.monitor, 2, 1).await;
        server.release.notify_one();
        busy.read_exact(&mut [0; 12]).await.unwrap();
        until(&server.monitor, 2, 0).await;
        drop(busy);
        until(&server.monitor, 1, 0).await;

        let stuck = server.send(&get("/forever")).await;
        until(&server.monitor, 2, 1).await;
        server.stop.cancel();
        let event = server.events.recv().await.unwrap();
        let address = stuck.local_addr().unwrap();
        assert!(matches!(event, Event::Aborted { peer } if peer == address));
        assert_eq!(server.monitor.stats().aborted, 1);
        assert_eq!(server.stop().await.aborted, 1);
    });
}

#[test]
fn a_full_or_abandoned_queue_does_not_affect_the_server() {
    for abandoned in [false, true] {
        let mut server = start(2, |_| ());
        within(async {
            if abandoned {
                server.events = Monitor::with_events(1).1;
            }
            for _ in 0..10 {
                let mut client = server.send(&get("/fail")).await;
                let mut start = [0; 12];
                client.read_exact(&mut start).await.unwrap();
                assert_eq!(&start, b"HTTP/1.1 500");
                while matches!(AsyncRead::read(&mut client, &mut [0; 99]).await, Ok(1..)) {}
            }
            until(&server.monitor, 0, 0).await;
            let stats = server.monitor.stats();
            let lost = if abandoned { 10 } else { 8 };
            assert_eq!((stats.failed, stats.lost_events), (10, lost));
            server.stop().await;
        });
    }
}

#[test]
fn events_end_with_the_last_monitor() {
    let (monitor, mut events) = Monitor::with_events(0);
    drop(monitor);
    assert!(within(events.recv()).is_none());
}

#[test]
fn abort_ends_the_grace_period_and_the_server() {
    // During the grace period, and without a shutdown before.
    for announced in [true, false] {
        let abort = CancellationToken::new();
        let token = abort.clone();
        let server = start(8, move |config| {
            config.grace = Duration::from_secs(1000);
            config.abort = token;
        });
        within(async {
            let _stuck = server.send(&get("/forever")).await;
            until(&server.monitor, 1, 1).await;
            if announced {
                server.stop.cancel();
                ritsu::time::sleep(Duration::from_millis(5)).await;
                assert_eq!(server.monitor.stats().connections, 1);
            }
            abort.cancel();
            assert_eq!(server.task.await.unwrap().unwrap().aborted, 1);
        });
    }
}
