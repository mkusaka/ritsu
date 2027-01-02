//! ritsu-http over TLS on the multi-worker runtime.
mod common;
use common::*;
use ritsu::{
    future::try_join,
    io::{TcpListener, TcpStream},
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::Phase;
use ritsu_http::{
    proto::{Headers, Method, Status},
    serve_with, Client, ClientConfig, ClientConnection, ConnectionConfig, Error, Exchange,
    Response, ServeConfig, ServeReport, TcpConnector,
};
use ritsu_tls::{
    http::{HttpsConnector, HttpsStream},
    rustls, Acceptor, Connector, TlsStream,
};
use std::{
    future::Future,
    io::{self, Write},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

/// Report the negotiated names, or return the body.
async fn answer(mut exchange: Exchange<TlsStream<TcpStream>>) -> Result<(), Error> {
    if exchange.request().method == Method::Post {
        let body = exchange.read_to_end(8 << 20).await?;
        return exchange.respond(Response::new(Status::OK).body(body)).await;
    }
    exchange.respond(Response::text(Status::OK, "secure")).await
}

struct Server {
    port: u16,
    stop: CancellationToken,
    /// Handshakes completed.
    ready: Arc<AtomicUsize>,
    task: ritsu::runtime::RemoteTask<io::Result<ServeReport>>,
}

impl Server {
    fn start(runtime: &Runtime, ca: &Authority, config: ServeConfig) -> Self {
        let mut tls = ca.server("localhost");
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = Acceptor::new(Arc::new(tls));
        let ready = Arc::new(AtomicUsize::new(0));
        let count = ready.clone();
        let setup = move |stream| {
            let (acceptor, count) = (acceptor.clone(), count.clone());
            async move {
                let stream = acceptor.accept(stream).await?;
                assert_eq!(stream.server_name(), Some("localhost"));
                assert_eq!(stream.alpn_protocol(), Some(&b"http/1.1"[..]));
                count.fetch_add(1, Ordering::Relaxed);
                Ok(stream)
            }
        };
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = CancellationToken::new();
        let serving = serve_with(
            listener,
            runtime.spawner(),
            config,
            stop.clone(),
            setup,
            answer,
        );
        let task = runtime.spawn(serving).ok().unwrap();
        Self {
            port,
            stop,
            ready,
            task,
        }
    }

    fn url(&self) -> String {
        format!("https://localhost:{}/", self.port)
    }

    fn handshakes(&self) -> usize {
        self.ready.load(Ordering::Relaxed)
    }

    async fn stop(self) -> ServeReport {
        self.stop.cancel();
        self.task.await.unwrap().unwrap()
    }
}

/// Long limits, so that only a hang can exceed them.
fn patient() -> ClientConfig {
    let mut config = ClientConfig::default();
    config.connect_timeout = Duration::from_secs(100);
    config
}
fn patient_server() -> ServeConfig {
    let mut config = ServeConfig::default();
    config.setup_timeout = Duration::from_secs(100);
    config.connection.max_body_bytes = Some(8 << 20);
    config
}

fn client(ca: &Authority) -> Client<HttpsConnector> {
    Client::new(
        HttpsConnector::new(TcpConnector::new(), ca.client()),
        patient(),
    )
}

/// Run the test itself on the runtime as well.
fn on(runtime: &Runtime, future: impl Future<Output = ()> + Send + 'static) {
    let task = runtime.spawn(future).ok().unwrap();
    run(task).expect("the test task panicked");
}

#[test]
fn an_interrupted_idle_check_still_sees_the_end_of_a_tls_connection() {
    const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    for (interruptions, closed) in [1, 2, 3, 1000]
        .into_iter()
        .flat_map(|count| [(count, false), (count, true)])
    {
        run(async {
            let ca = Authority::new();
            let (a, b) = pipe(1 << 16, SMOOTH, SMOOTH);
            let (sent, received) = (a.outgoing(), b.outgoing());
            let connector = Connector::new(Arc::new(ca.client()));
            let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
            let (a, mut server) =
                try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
                    .await
                    .unwrap();
            let mut client = ClientConnection::new(a, ConnectionConfig::default());
            let mut host = Headers::new();
            host.append("Host", "localhost").unwrap();
            let mut request = [0; 256];
            for round in 0..2 {
                if round == 1 {
                    received.interrupt(interruptions);
                    if closed {
                        server.shutdown().await.unwrap();
                    }
                    // Repeated interruptions leave open whether the server has closed.
                    if closed || interruptions > 1 {
                        let result = client.send(&Method::Get, "/", &host, b"").await;
                        assert!(matches!(result, Err(Error::InvalidState(_))));
                        assert_eq!(sent.buffered(), 0, "wrote without a finished check");
                        return;
                    }
                }
                let answer = async {
                    assert!(server.read(&mut request).await? > 0);
                    server.write_all(OK).await?;
                    server.flush().await
                };
                let ask = async {
                    client.send(&Method::Get, "/", &host, b"").await.unwrap();
                    assert_eq!(client.read_to_end(2).await.unwrap(), b"ok");
                    Ok(())
                };
                try_join(answer, ask).await.unwrap();
            }
        });
    }
}

#[test]
fn requests_reuse_one_verified_connection() {
    let runtime = Runtime::new(4, 64).unwrap();
    let ca = Authority::new();
    let server = Server::start(&runtime, &ca, patient_server());
    let client = client(&ca);
    on(&runtime, async move {
        let url = server.url();
        for _ in 0..3 {
            let mut response = client.get(&url).await.unwrap();
            assert_eq!(response.read_to_end(16).await.unwrap(), b"secure");
        }
        let body = pattern(3 << 20);
        let mut response = client
            .request(Method::Post, &url, Headers::new(), body.clone())
            .await
            .unwrap();
        assert!(response.read_to_end(body.len()).await.unwrap() == body);
        drop(response);
        assert_eq!(client.idle_connections(), 1);
        assert_eq!(server.handshakes(), 1);
        let report = server.stop().await;
        assert_eq!((report.accepted, report.failed), (1, 0));
    });
}

#[test]
fn http_and_https_origins_have_separate_pools() {
    let runtime = Runtime::new(2, 64).unwrap();
    let ca = Authority::new();
    let server = Server::start(&runtime, &ca, patient_server());
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let plain = format!(
        "http://localhost:{}/",
        listener.local_addr().unwrap().port()
    );
    let stop = CancellationToken::new();
    let handler =
        |exchange: Exchange<TcpStream>| async move { exchange_text(exchange, "plain").await };
    let serving = ritsu_http::serve(
        listener,
        runtime.spawner(),
        ServeConfig::default(),
        stop.clone(),
        handler,
    );
    let task = runtime.spawn(serving).ok().unwrap();
    let client = client(&ca);
    on(&runtime, async move {
        for _ in 0..2 {
            for (url, text) in [(&plain, "plain"), (&server.url(), "secure")] {
                let mut response = client.get(url).await.unwrap();
                assert_eq!(response.read_to_end(16).await.unwrap(), text.as_bytes());
            }
        }
        assert_eq!(client.idle_connections(), 2);
        // The wrong scheme for a port fails instead of falling back.
        let downgraded = server.url().replace("https", "http");
        assert!(client.get(&downgraded).await.is_err());
        let upgraded = plain.replace("http", "https");
        assert!(client.get(&upgraded).await.is_err());
        assert_eq!(server.handshakes(), 1);
        server.stop().await;
        stop.cancel();
        assert_eq!(task.await.unwrap().unwrap().accepted, 2);
    });
}

async fn exchange_text(mut exchange: Exchange<TcpStream>, text: &str) -> Result<(), Error> {
    exchange.respond(Response::text(Status::OK, text)).await
}

#[test]
fn the_host_of_the_origin_is_verified() {
    let runtime = Runtime::new(2, 64).unwrap();
    let ca = Authority::new();
    let server = Server::start(&runtime, &ca, patient_server());
    let trusted = client(&ca);
    let stranger = client(&Authority::new());
    on(&runtime, async move {
        // The certificate names localhost, not its address.
        let address = server.url().replace("localhost", "127.0.0.1");
        for (client, url) in [(&trusted, &address), (&stranger, &server.url())] {
            let Err(Error::Io(error)) = client.get(url).await.map(drop) else {
                panic!("an unverified server was accepted");
            };
            let error = error.get_ref().unwrap().downcast_ref::<rustls::Error>();
            assert!(
                matches!(error, Some(rustls::Error::InvalidCertificate(_))),
                "{error:?}"
            );
            assert_eq!(client.idle_connections(), 0);
        }
        assert_eq!(server.handshakes(), 0);
        // Shutdown may overtake the alert of the last client, so do not count
        // failures.
        assert_eq!(server.stop().await.accepted, 2);
    });
}

/// The first bytes of a genuine handshake.
fn client_hello(ca: &Authority) -> Vec<u8> {
    let config = Arc::new(ca.client());
    let mut conn = rustls::ClientConnection::new(config, name("localhost")).unwrap();
    let mut hello = Vec::new();
    conn.write_tls(&mut hello).unwrap();
    hello
}

#[test]
fn many_clients_are_served_beside_stalled_and_vanished_handshakes() {
    const CLIENTS: usize = 64;
    const STALLED: usize = 24;
    let runtime = Runtime::new(4, 256).unwrap();
    let ca = Authority::new();
    let server = Server::start(&runtime, &ca, patient_server());
    let client = client(&ca);
    let hello = client_hello(&ca);
    let spawner = runtime.spawner();
    on(&runtime, async move {
        let address = ([127, 0, 0, 1], server.port).into();
        let mut stalled = Vec::new();
        for index in 0..STALLED {
            let mut stream = TcpStream::connect(address).await.unwrap();
            // Silent, cut inside a record, and waiting after a whole hello.
            let length = [0, hello.len() / 2, hello.len()][index % 3];
            stream.write_all(&hello[..length]).await.unwrap();
            stalled.push(stream);
            let mut vanishing = TcpStream::connect(address).await.unwrap();
            vanishing.write_all(&hello[..length]).await.unwrap();
        }
        let mut tasks = Vec::new();
        for index in 0..CLIENTS {
            let (client, url) = (client.clone(), server.url());
            let task = spawner.spawn(async move {
                let body = vec![index as u8; 40_000];
                for _ in 0..3 {
                    let mut response = client
                        .request(Method::Post, &url, Headers::new(), body.clone())
                        .await
                        .unwrap();
                    assert!(response.read_to_end(body.len()).await.unwrap() == body);
                }
            });
            tasks.push(task.ok().unwrap());
        }
        for task in tasks {
            task.await.expect("a request failed");
        }
        let handshakes = server.handshakes();
        assert!((1..=CLIENTS * 3).contains(&handshakes));
        // Shutdown abandons the stalled handshakes at once.
        let report = server.stop().await;
        assert_eq!(report.accepted as usize, handshakes + 2 * STALLED);
        assert_eq!(report.aborted, 0);
        drop(stalled);
    });
}

#[test]
fn the_server_ends_a_connection_with_close_notify() {
    let runtime = Runtime::new(2, 64).unwrap();
    let ca = Authority::new();
    let server = Server::start(&runtime, &ca, patient_server());
    let mut config = ca.client();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = Connector::new(Arc::new(config));
    on(&runtime, async move {
        let address = ([127, 0, 0, 1], server.port).into();
        let stream = TcpStream::connect(address).await.unwrap();
        let mut stream = connector.connect(name("localhost"), stream).await.unwrap();
        let request = b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
        stream.write_all(request).await.unwrap();
        let mut response = Vec::new();
        let mut piece = [0; 256];
        loop {
            // A missing close_notify would be UnexpectedEof.
            let count = stream.read(&mut piece).await.unwrap();
            if count == 0 {
                break;
            }
            response.extend(&piece[..count]);
        }
        assert!(response.ends_with(b"\r\n\r\nsecure"));
        stream.shutdown().await.unwrap();
        drop(stream);
        server.stop().await;
    });
}

#[test]
fn a_silent_client_loses_its_connection_after_the_handshake_timeout() {
    let runtime = Runtime::new(2, 64).unwrap();
    let ca = Authority::new();
    let mut config = ServeConfig::default();
    config.setup_timeout = Duration::from_millis(20);
    let server = Server::start(&runtime, &ca, config);
    on(&runtime, async move {
        let address = ([127, 0, 0, 1], server.port).into();
        let mut stream = TcpStream::connect(address).await.unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
        assert_eq!(server.stop().await.failed, 1);
    });
}

#[test]
fn a_silent_server_fails_the_connect_timeout() {
    run(async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut config = ClientConfig::default();
        config.connect_timeout = Duration::from_millis(20);
        let connector = HttpsConnector::new(TcpConnector::new(), Authority::new().client());
        let client: Client<HttpsConnector> = Client::new(connector, config);
        let error = client.get(&format!("https://localhost:{port}/")).await;
        assert!(matches!(
            error.map(drop),
            Err(Error::Timeout(Phase::Connect))
        ));
    });
}

#[test]
fn connections_name_their_kind() {
    fn is_send<T: Send>() {}
    is_send::<HttpsStream<TcpStream>>();
    is_send::<Client<HttpsConnector>>();
}

#[test]
fn curl_accepts_the_server() {
    let version = Command::new("curl").arg("--version").output();
    if !version.is_ok_and(|output| output.status.success()) {
        eprintln!("skipped, curl is not available");
        return;
    }
    let runtime = Runtime::new(2, 64).unwrap();
    let ca = Authority::new();
    let server = Server::start(&runtime, &ca, patient_server());
    let file = format!("ritsu-tls-curl-{}.pem", std::process::id());
    let roots = std::env::temp_dir().join(file);
    std::fs::write(&roots, ca.pem()).unwrap();
    let mut child = Command::new("curl")
        // Ignore the user's configuration and any proxy.
        .args(["-q", "--noproxy", "*", "-sS", "--max-time", "60"])
        .args(["-w", "[%{num_connects}]", "--cacert"])
        .arg(&roots)
        .args(["--data-binary", "@-", &server.url(), &server.url()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"over TLS").unwrap();
    let output = child.wait_with_output().unwrap();
    let _ = std::fs::remove_file(&roots);
    assert!(output.status.success(), "{}", output.status);
    // The second transfer reports zero new connections.
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text, "over TLS[1]over TLS[0]");
    run(server.stop());
}
