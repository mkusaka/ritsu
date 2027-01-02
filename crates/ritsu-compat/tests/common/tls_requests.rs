use super::*;
use ritsu_http::{Event, Monitor, Stage};
use ritsu_tls::{rustls, Acceptor};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

const H1: &str = "http/1.1";
const H2: &str = "h2";
const OFFERS: &[&[&str]] = &[&[], &[H1], &[H2], &[H1, H2], &[H2, H1]];

#[test]
fn both_orders_singletons_and_missing_alpn() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    let ca = tls::Authority::new();
    for &server in OFFERS {
        let acceptor = tls::acceptor(&ca, server);
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let setup = move |io| {
            let acceptor = acceptor.clone();
            async move {
                let io = acceptor.accept(io).await?;
                let protocol = Protocol::alpn(io.alpn_protocol())?;
                Ok((io, protocol))
            }
        };
        let serving = serve_requests(
            listener,
            rt.spawner(),
            ServeConfig::default(),
            stop.clone(),
            setup,
            echo,
        );
        let task = rt.spawn(serving).ok().unwrap();
        within(async {
            let mut rejected = 0;
            for &client in OFFERS {
                let expected = server
                    .iter()
                    .find(|p| client.contains(p))
                    .map(|p| p.as_bytes());
                let io = TcpStream::connect(addr).await.unwrap();
                let result = tls::connector(&ca, client)
                    .connect(tls::name("localhost"), io)
                    .await;
                if expected.is_none() && !server.is_empty() && !client.is_empty() {
                    let error = result.unwrap_err();
                    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                    assert!(matches!(
                        error.get_ref().unwrap().downcast_ref::<rustls::Error>(),
                        Some(rustls::Error::AlertReceived(
                            rustls::AlertDescription::NoApplicationProtocol
                        ))
                    ));
                    rejected += 1;
                } else {
                    let io = result.unwrap();
                    assert_eq!(io.alpn_protocol(), expected);
                    let protocol = if expected == Some(b"h2") {
                        Protocol::H2
                    } else {
                        Protocol::Http11
                    };
                    exercise(io, protocol, &executor, "echo", 200).await;
                }
            }
            stop.cancel();
            let report = task.await.unwrap().unwrap();
            assert_eq!(report.accepted, 5);
            assert_eq!(report.failed, rejected);
            assert_eq!(report.aborted, 0);
        });
    }
}

// POST / with a declared two-byte body, split at a known application cut.
async fn begin(io: &mut tls::Secure, protocol: Protocol, complete: bool) {
    if protocol == Protocol::Http11 {
        io.write_all(b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\na")
            .await
            .unwrap();
        if complete {
            io.write_all(b"b").await.unwrap();
        }
    } else {
        io.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\x00\x00\x00\x04\x00\x00\x00\x00\x00")
            .await
            .unwrap();
        // Indexed POST, https and /; literal authority and content-length.
        io.write_all(
            b"\x00\x00\x12\x01\x04\x00\x00\x00\x01\x83\x87\x84\x01\x09localhost\x0f\x0d\x012",
        )
        .await
        .unwrap();
        io.write_all(b"\x00\x00\x01\x00\x00\x00\x00\x00\x01a")
            .await
            .unwrap();
        if complete {
            io.write_all(b"\x00\x00\x01\x00\x01\x00\x00\x00\x01b")
                .await
                .unwrap();
        }
    }
    io.flush().await.unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    ClientFirst,
    ServerFirst,
    Body,
    Write,
}

async fn reply(io: &mut tls::Secure, protocol: Protocol, cut: Cut) {
    let mut body = Vec::new();
    if protocol == Protocol::H2 {
        loop {
            let mut head = [0; 9];
            io.read_exact(&mut head).await.unwrap();
            let len = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
            assert!(len <= 16384);
            let mut payload = vec![0; len];
            io.read_exact(&mut payload).await.unwrap();
            if head[3] == 0 {
                assert_eq!(&head[5..], &[0, 0, 0, 1]);
                body.extend(payload);
                if cut == Cut::Write || head[4] & 1 != 0 {
                    break;
                }
            }
        }
    } else {
        let mut wire = Vec::new();
        loop {
            let mut buf = [0; 4096];
            let n = io.read(&mut buf).await.unwrap();
            assert_ne!(n, 0);
            wire.extend_from_slice(&buf[..n]);
            if let Some(end) = wire.windows(4).position(|w| w == b"\r\n\r\n") {
                if wire.len() >= end + 4 + 5 {
                    assert!(wire.starts_with(b"HTTP/1.1 200"));
                    body = wire.split_off(end + 4);
                    break;
                }
            }
        }
    }
    if cut == Cut::Write {
        assert!(body.starts_with(b"zzzzz"));
    } else {
        assert_eq!(body, b"reply");
    }
}

#[test]
fn close_at_request_and_response_boundaries() {
    let rt = Runtime::new(2, 128).unwrap();
    let ca = tls::Authority::new();
    for (offer, protocol) in [(H1, Protocol::Http11), (H2, Protocol::H2)] {
        for cut in [Cut::ClientFirst, Cut::ServerFirst, Cut::Body, Cut::Write] {
            let acceptor = tls::acceptor(&ca, &[offer]);
            let (listener, addr) = bind();
            let stop = CancellationToken::new();
            let setup = move |io| {
                let acceptor = acceptor.clone();
                async move {
                    let io = acceptor.accept(io).await?;
                    let protocol = Protocol::alpn(io.alpn_protocol())?;
                    Ok((io, protocol))
                }
            };
            let prefix = CancellationToken::new();
            let seen = prefix.clone();
            let handle = move |mut x: RequestExchange<ritsu_tls::TlsStream<TcpStream>>| {
                let seen = seen.clone();
                async move {
                    assert_eq!(x.request().protocol, protocol);
                    let mut byte = [0];
                    assert_eq!(x.read(&mut byte).await?, 1);
                    assert_eq!(byte, [b'a']);
                    seen.cancel();
                    let rest = x.read_to_end(2).await?;
                    assert_eq!(rest, b"b");
                    if cut == Cut::Write {
                        x.start(Status::OK, Headers::new(), Some(1 << 26)).await?;
                        for _ in 0..4096 {
                            x.write(&[b'z'; 16384]).await?;
                        }
                        x.finish().await
                    } else {
                        x.respond(Response::new(Status::OK).body(b"reply".to_vec()))
                            .await
                    }
                }
            };
            let config = ServeConfig::default();
            let monitor = config.monitor.clone();
            let task = rt
                .spawn(serve_requests(
                    listener,
                    rt.spawner(),
                    config,
                    stop.clone(),
                    setup,
                    handle,
                ))
                .ok()
                .unwrap();
            within(async {
                let io = TcpStream::connect(addr).await.unwrap();
                let mut io = tls::connector(&ca, &[offer])
                    .connect(tls::name("localhost"), io)
                    .await
                    .unwrap();
                begin(&mut io, protocol, cut != Cut::Body).await;
                prefix.cancelled().await;
                if cut != Cut::Body {
                    reply(&mut io, protocol, cut).await;
                }
                match cut {
                    Cut::Body | Cut::Write => drop(io),
                    Cut::ClientFirst => io.close_write().await.unwrap(),
                    Cut::ServerFirst => {
                        stop.cancel();
                        while io.read(&mut [0; 1024]).await.unwrap() != 0 {}
                        io.close_write().await.unwrap();
                    }
                }
                common::until("connection released", || monitor.stats().connections == 0).await;
                stop.cancel();
                let report = task.await.unwrap().unwrap();
                assert_eq!(report.aborted, 0);
                assert_eq!(monitor.stats().requests, 0);
                assert_eq!(
                    report.failed,
                    u64::from(matches!(cut, Cut::Body | Cut::Write)),
                    "{protocol:?} {cut:?}"
                );
            });
        }
    }
}

#[test]
fn client_deadline_drops_a_silent_or_partial_server_flight() {
    let ca = tls::Authority::new();
    for offer in [H1, H2] {
        for partial in [false, true] {
            let (listener, addr) = bind();
            let mut config = ca.client();
            config.alpn_protocols = vec![offer.as_bytes().to_vec()];
            let config = Arc::new(config);
            within(async {
                let client = async {
                    let io = TcpStream::connect(addr).await.unwrap();
                    let connector = ritsu_tls::Connector::new(config.clone());
                    assert!(ritsu::time::timeout(
                        Duration::from_millis(500),
                        connector.connect(tls::name("localhost"), io)
                    )
                    .await
                    .is_err());
                };
                let server = async {
                    let (mut io, _) = listener.accept().await.unwrap();
                    let mut hello = [0; 4096];
                    assert_ne!(io.read(&mut hello).await.unwrap(), 0);
                    if partial {
                        io.write_all(&[22, 3, 3, 0]).await.unwrap();
                    }
                    while io.read(&mut hello).await.unwrap() != 0 {}
                };
                join(client, server).await;
            });
            assert_eq!(Arc::strong_count(&config), 1);
        }
    }
}

// Stop inside a real write after the peer has one byte, without relying on
// socket buffer sizes. A retained operation also retains the witness.
struct Stall<W> {
    writer: W,
    flights_left: Option<usize>,
    witness: Arc<AtomicBool>,
}

impl<W: ritsu::io::AsyncWrite> ritsu::io::AsyncWrite for Stall<W> {
    async fn write<'a>(&'a mut self, bytes: &'a [u8]) -> io::Result<usize> {
        if self.flights_left == Some(0) {
            self.writer.write(&bytes[..1]).await?;
            self.witness.store(true, Ordering::Release);
            return std::future::pending().await;
        }
        self.writer.write(bytes).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.writer.flush().await?;
        self.flights_left = self.flights_left.map(|n| n.saturating_sub(1));
        Ok(())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.writer.close_write().await
    }
}

#[test]
fn client_deadline_drops_a_suspended_hello_or_finished() {
    let ca = tls::Authority::new();
    for offer in [H1, H2] {
        for flight in [0, 1] {
            let (listener, addr) = bind();
            let witness = Arc::new(AtomicBool::new(false));
            within(async {
                let client = async {
                    let (read, writer) = TcpStream::connect(addr).await.unwrap().into_split();
                    let write = Stall {
                        writer,
                        flights_left: Some(flight),
                        witness: witness.clone(),
                    };
                    let connector = tls::connector(&ca, &[offer]);
                    assert!(ritsu::time::timeout(
                        Duration::from_millis(500),
                        connector.connect(tls::name("localhost"), (read, write))
                    )
                    .await
                    .is_err());
                };
                let server = async {
                    let (io, _) = listener.accept().await.unwrap();
                    assert!(tls::acceptor(&ca, &[offer]).accept(io).await.is_err());
                };
                join(client, server).await;
            });
            assert!(witness.load(Ordering::Acquire));
            assert_eq!(Arc::strong_count(&witness), 1);
        }
    }
}

#[test]
fn setup_deadline_reclaims_the_only_slot() {
    let rt = Runtime::new(2, 128).unwrap();
    let executor = HyperExecutor::new(rt.spawner());
    let ca = tls::Authority::new();
    for (offer, protocol) in [(H1, Protocol::Http11), (H2, Protocol::H2)] {
        let mut server = ca.server("localhost");
        server.alpn_protocols = vec![offer.as_bytes().to_vec()];
        let config = Arc::new(server);
        let acceptor = Acceptor::new(config.clone());
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let arm = Arc::new(AtomicBool::new(false));
        let witness = Arc::new(AtomicBool::new(false));
        let armed = arm.clone();
        let held = witness.clone();
        let setup = move |io: TcpStream| {
            let acceptor = acceptor.clone();
            let (read, writer) = io.into_split();
            let write = Stall {
                writer,
                flights_left: armed.swap(false, Ordering::AcqRel).then_some(0),
                witness: held.clone(),
            };
            async move {
                let io = acceptor.accept((read, write)).await?;
                let protocol = Protocol::alpn(io.alpn_protocol())?;
                Ok((io, protocol))
            }
        };
        let (monitor, mut events) = Monitor::with_events(8);
        let mut limits = ServeConfig::default();
        limits.max_connections = 1;
        limits.setup_timeout = Duration::from_millis(500);
        limits.monitor = monitor.clone();
        let task = rt
            .spawn(serve_requests(
                listener,
                rt.spawner(),
                limits,
                stop.clone(),
                setup,
                echo,
            ))
            .ok()
            .unwrap();
        within(async {
            let mut client = ca.client();
            client.alpn_protocols = vec![offer.as_bytes().to_vec()];
            let mut conn =
                rustls::ClientConnection::new(Arc::new(client), tls::name("localhost")).unwrap();
            let mut hello = Vec::new();
            conn.write_tls(&mut hello).unwrap();
            for (i, n) in [0, 32, hello.len(), hello.len()].into_iter().enumerate() {
                arm.store(i == 3, Ordering::Release);
                let mut io = TcpStream::connect(addr).await.unwrap();
                for (index, byte) in hello[..n].iter().enumerate() {
                    match io.write_all(std::slice::from_ref(byte)).await {
                        // Closing with unread input can reset the connection instead of sending EOF.
                        Err(error)
                            if i == 1
                                && matches!(
                                    error.kind(),
                                    io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                                ) =>
                        {
                            break
                        }
                        result => result.unwrap(),
                    }
                    if i == 1 {
                        // Keep progressing until the original setup deadline wins.
                        match ritsu::time::timeout(Duration::from_millis(80), io.read(&mut [0]))
                            .await
                        {
                            Ok(Ok(0)) => break,
                            Ok(Err(error)) if error.kind() == io::ErrorKind::ConnectionReset => {
                                break
                            }
                            Err(_) => assert!(index + 1 < n, "progress renewed the setup deadline"),
                            other => panic!("unexpected partial hello reply: {other:?}"),
                        }
                    }
                }
                let mut received = 0;
                loop {
                    match io.read(&mut [0; 4096]).await {
                        Ok(0) => break,
                        Err(error) if i == 1 && error.kind() == io::ErrorKind::ConnectionReset => {
                            break
                        }
                        result => received += result.unwrap(),
                    }
                }
                assert_eq!(received > 0, n == hello.len());
                common::until("setup released", || {
                    monitor.stats().failed == i as u64 + 1 && monitor.stats().connections == 0
                })
                .await;
                // The one place is taken, which the server also reports.
                let failed = std::iter::from_fn(|| events.try_recv())
                    .find(|event| !matches!(event, Event::ConnectionLimit { .. }));
                assert!(matches!(
                    failed,
                    Some(Event::Failed {
                        stage: Stage::Setup,
                        error: Error::Timeout(Phase::ConnectionSetup),
                        ..
                    })
                ));
                assert_eq!(Arc::strong_count(&config), 2);
                assert_eq!(Arc::strong_count(&witness), 2);
                assert_eq!(witness.load(Ordering::Acquire), i == 3);
                if i == 3 {
                    assert_eq!(received, 1);
                }
                let io = TcpStream::connect(addr).await.unwrap();
                let io = tls::connector(&ca, &[offer])
                    .connect(tls::name("localhost"), io)
                    .await
                    .unwrap();
                exercise(io, protocol, &executor, "echo", 200).await;
            }
            stop.cancel();
            let report = task.await.unwrap().unwrap();
            assert_eq!((report.accepted, report.failed, report.aborted), (8, 4, 0));
        });
    }
}
