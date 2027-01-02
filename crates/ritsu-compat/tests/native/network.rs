use super::*;
use crate::{common::bind, tls};
use mail::{Server, CHUNK, MIB};
use ritsu::{
    future::join,
    io::{AsyncRead, AsyncWrite, TcpStream},
    time::timeout,
};
use std::{future::Future, sync::atomic::Ordering::Relaxed};
use tests::Socket;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    Preface,
    Partial,
    Block,
    Idle,
    Tiny,
    Fatal,
    HalfClose,
    Reset,
    Truncate,
    Queued,
    Blocked,
    Controls,
    Shutdown,
    Grace,
    Drain,
    WrongProtocol,
    NoAlpn,
}
use Case::*;
const GET: &[u8] = b"\x82\x86\x84\x01\x01x";

#[test]
fn tcp_and_tls() {
    let rt = Runtime::new(1, 256).unwrap();
    let ca = tls::Authority::new();
    for encrypted in [false, true] {
        for case in [
            Preface,
            Partial,
            Block,
            Idle,
            Tiny,
            Fatal,
            HalfClose,
            Reset,
            Truncate,
            Queued,
            Blocked,
            Controls,
            Shutdown,
            Grace,
            Drain,
            WrongProtocol,
            NoAlpn,
        ] {
            if !encrypted && matches!(case, Truncate | NoAlpn) {
                continue;
            }
            eprintln!("{case:?} tls={encrypted}");
            rt.block_on(timeout(Duration::from_secs(30), async {
                let (listener, addr) = bind();
                let client = TcpStream::connect(addr).await.unwrap();
                let server = listener.accept().await.unwrap().0;
                if case == Reset {
                    client.set_linger(Some(Duration::ZERO)).unwrap();
                }
                if matches!(case, Blocked | Controls) {
                    client.set_recv_buffer_size(4096).unwrap();
                    server.set_send_buffer_size(4096).unwrap();
                }
                if encrypted {
                    let offers: &[&str] = if case == NoAlpn { &[] } else { &["h2"] };
                    let (client, server) = join(
                        tls::connector(&ca, offers).connect(tls::name("localhost"), client),
                        tls::acceptor(&ca, &["h2"]).accept(server),
                    )
                    .await;
                    let (mut client, mut server) = (client.unwrap(), server.unwrap());
                    assert_eq!(client.alpn_protocol(), server.alpn_protocol());
                    if server.alpn_protocol() != Some(b"h2") {
                        assert_eq!(case, NoAlpn);
                        send(&mut client, frame::PREFACE).await;
                        server.close_write().await.unwrap();
                        assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
                        return;
                    }
                    assert_ne!(case, NoAlpn);
                    exercise(&rt, case, client, server).await;
                } else {
                    exercise(&rt, case, client, server).await;
                }
            }))
            .unwrap();
        }
    }
}

async fn send(peer: &mut impl AsyncWrite, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        let n = peer.write(bytes).await.unwrap();
        assert_ne!(n, 0);
        bytes = &bytes[n..];
    }
    peer.flush().await.unwrap();
}

fn input(case: Case) -> Socket {
    let mut wire = Socket::default();
    wire.frame(
        4,
        0,
        0,
        match case {
            Queued => &[0, 4, 0, 0, 0, 0],
            Blocked | Controls => &[0, 4, 0, 16, 0, 0],
            _ => &[],
        },
    );
    wire.frame(4, 1, 0, &[]);
    match case {
        Preface => wire.input.truncate(3),
        Partial => wire.input.extend([0, 0, 8, 6, 0, 0, 0, 0, 0, 1]),
        Block => wire.frame(1, 0, 1, GET),
        Idle | Fatal | WrongProtocol => (),
        Tiny => {
            for _ in 0..4096 {
                wire.frame(99, 0, 0, &[]);
            }
        }
        Blocked | Controls => {
            wire.frame(8, 0, 0, &(MIB as u32).to_be_bytes());
            wire.frame(1, 5, 1, GET);
        }
        Queued => {
            // 100 of them fit the 1 MiB of open heads of one connection.
            let head = tests::acceptance::head_of(10 * 1024);
            for i in 0..100 {
                for (j, chunk) in head.chunks(PAGE).enumerate() {
                    let flags = if (j + 1) * PAGE >= head.len() { 4 } else { 0 };
                    wire.frame(if j == 0 { 1 } else { 9 }, flags, 2 * i + 1, chunk);
                }
            }
        }
        _ => wire.frame(1, 4, 1, GET),
    }
    wire
}

async fn probe_neighbour(healthy: &mut crate::common::Sender) -> Duration {
    use http_body_util::{BodyExt, Full};
    let mut samples = [Duration::ZERO; 32];
    for sample in &mut samples {
        let started = std::time::Instant::now();
        let request = Request::get("http://localhost/probe")
            .body(Full::new(Bytes::new())).unwrap();
        let response = healthy.send_request(request).await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.into_body().collect().await.unwrap().to_bytes(), "healthy");
        *sample = started.elapsed();
    }
    samples.sort_unstable();
    let p99 = samples[(99 * samples.len()).div_ceil(100) - 1];
    assert!(p99 <= Duration::from_millis(500), "p99={p99:?}");
    p99
}

#[test]
fn public_entry_keeps_serving_a_neighbour_during_peer_replays() {
    use crate::common::{connect, until, within};
    use ritsu_compat::HyperExecutor;
    use ritsu_http::{requests::{serve_requests, Protocol}, Error as HttpError};

    for (case, reduced_head_limit) in [(Blocked, false), (Reset, false), (Block, false), (Queued, false), (Queued, true)] {
        let rt = Runtime::new(1, 256).unwrap();
        let executor = HyperExecutor::new(rt.spawner());
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let mut config = ServeConfig::default();
        config.connection.header_timeout = Duration::from_millis(500);
        config.connection.write_timeout = Duration::from_millis(500);
        if reduced_head_limit {
            config.connection.limits.head_bytes = 8 << 10;
        }
        let monitor = config.monitor.clone();
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reply_completed = completed.clone();
        let serve = serve_requests(listener, rt.spawner(), config, stop.clone(),
            move |tcp| async move {
                if case == Blocked { tcp.set_send_buffer_size(4096)?; }
                Ok((tcp, Protocol::H2))
            }, move |mut x| {
                let completed = reply_completed.clone();
                async move {
                    if x.request().path() == "/probe" {
                        return x.respond(Response::text(Status::OK, "healthy")).await;
                    }
                    if case == Blocked {
                        x.respond(Response::new(Status::OK).body(vec![7; MIB])).await?;
                        completed.store(true, Relaxed);
                        return Ok(());
                    }
                    std::future::pending::<Result<(), HttpError>>().await
                }
            });
        let (report, ()) = within(join(serve, async {
            let mut peer = TcpStream::connect(addr).await.unwrap();
            if case == Blocked { peer.set_recv_buffer_size(4096).unwrap(); }
            let mut healthy = connect(addr, &executor).await;
            let (loaded, ready) = ritsu::channel::bounded(1);
            let (probed, finished) = ritsu::channel::bounded(1);
            let replay = async {
                // An ACK is only legal after the server's SETTINGS have arrived.
                let mut seen = Vec::new();
                while seen.len() < 9 || seen.len() < 9 + usize::from(seen[2]) {
                    let mut byte = [0];
                    assert_eq!(peer.read(&mut byte).await.unwrap(), 1);
                    seen.push(byte[0]);
                }
                let bytes: Vec<_> = input(case).input.into_iter().collect();
                peer.write_all(&bytes).await.unwrap();
                    if reduced_head_limit {
                    until("decoded head rejection", || monitor.stats().header_limit_rejections > 0).await;
                } else if case != Block {
                    until("replay admission", || monitor.stats().total_requests > 0).await;
                }
                    if case == Reset {
                    peer.set_linger(Some(Duration::ZERO)).unwrap();
                    drop(peer);
                    loaded.send(()).await.unwrap();
                    until("reset cancels the handler", || monitor.stats().failed > 0).await;
                } else {
                    loaded.send(()).await.unwrap();
                    // Keep this peer open and unread across the healthy probes.
                    finished.recv().await.unwrap();
                    if case == Block {
                        until("fragment deadline", || monitor.stats().failed > 0).await;
                    }
                    if case == Blocked {
                        until("write stall releases the handler", || monitor.stats().requests == 0).await;
                        assert!(!completed.load(Relaxed), "peer drained a reply that should stall");
                    }
                    drop(peer);
                }
            };
            let probes = async {
                ready.recv().await.unwrap();
                let p99 = probe_neighbour(&mut healthy).await;
                eprintln!("{case:?} reduced_head_limit={reduced_head_limit}: 32/32, p99={p99:?}");
                if case != Reset { probed.send(()).await.unwrap(); }
            };
            join(replay, probes).await;
            stop.cancel();
        }));
        let report = report.unwrap();
        assert_eq!(report.accepted, 2);
        assert!(report.running_handlers.is_empty(), "{report:?}");
    }
}

// Feed the existing model/decoder fixtures only into the listener's local test
// transport. The healthy neighbour goes through a real loopback connection.
enum ReplayIo {
    Network(TcpStream),
    Fixture {
        io: Socket,
        start: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
        before_ack: Option<usize>,
    },
}

impl PollRead for ReplayIo {
    fn poll_read(&mut self, s: &mut PollState, cx: &mut Context<'_>, dst: &mut [u8]) -> Poll<io::Result<usize>> {
        match self {
            Self::Network(tcp) => tcp.poll_read(s, cx, dst),
            Self::Fixture { io, start, before_ack } => {
                if let Some(gate) = start {
                    if gate.as_mut().poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                    *start = None;
                }
                match before_ack {
                    Some(0) => Poll::Pending,
                    Some(left) => {
                        let limit = (*left).min(dst.len());
                        let result = io.poll_read(s, cx, &mut dst[..limit]);
                        if let Poll::Ready(Ok(read)) = &result {
                            *left -= read;
                        }
                        result
                    }
                    None => io.poll_read(s, cx, dst),
                }
            }
        }
    }
}

impl PollWrite for ReplayIo {
    fn poll_write(&mut self, s: &mut PollState, cx: &mut Context<'_>, src: &[u8]) -> Poll<io::Result<usize>> {
        match self {
            Self::Network(io) => io.poll_write(s, cx, src),
            Self::Fixture { io, .. } => io.poll_write(s, cx, src),
        }
    }
    fn poll_write_vectored(&mut self, s: &mut PollState, cx: &mut Context<'_>, src: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        match self {
            Self::Network(io) => io.poll_write_vectored(s, cx, src),
            Self::Fixture { io, .. } => io.poll_write_vectored(s, cx, src),
        }
    }
    fn poll_flush(&mut self, s: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self {
            Self::Network(io) => io.poll_flush(s, cx),
            Self::Fixture { io, before_ack, .. } => {
                let result = io.poll_flush(s, cx);
                if before_ack.is_some() && matches!(&result, Poll::Ready(Ok(()))) {
                    // The fixture must not acknowledge SETTINGS it has not received.
                    if let Some(header) = io.out.get(..9) {
                        let length = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
                        if io.out.len() >= 9 + length {
                            assert_eq!(&header[3..9], &[4, 0, 0, 0, 0, 0]);
                            *before_ack = None;
                            cx.waker().wake_by_ref();
                        }
                    }
                }
                result
            }
        }
    }
    fn poll_close_write(&mut self, s: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self {
            Self::Network(io) => io.poll_close_write(s, cx),
            Self::Fixture { io, .. } => io.poll_close_write(s, cx),
        }
    }
}

fn budget_replay() -> (Socket, usize) {
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    let before_ack = io.input.len();
    io.frame(4, 1, 0, &[]);
    (io, before_ack)
}

#[test]
fn replay_ack_waits_for_the_complete_server_settings() {
    let (io, before_ack) = budget_replay();
    let mut replay = ReplayIo::Fixture {
        io,
        start: Some(Box::pin(std::future::ready(()))),
        before_ack: Some(before_ack),
    };
    let mut state = PollState::default();
    let cx = &mut Context::from_waker(std::task::Waker::noop());
    let mut input = [0; 64];
    let settings = frame::Codec::new();
    let (partial, last) = settings.pending().split_at(settings.pending().len() - 1);
    assert!(matches!(replay.poll_read(&mut state, cx, &mut input), Poll::Ready(Ok(n)) if n == before_ack));
    assert!(replay.poll_read(&mut state, cx, &mut input).is_pending());
    assert!(matches!(replay.poll_write(&mut state, cx, partial), Poll::Ready(Ok(n)) if n == partial.len()));
    assert!(matches!(replay.poll_flush(&mut state, cx), Poll::Ready(Ok(()))));
    assert!(replay.poll_read(&mut state, cx, &mut input).is_pending());
    assert!(matches!(replay.poll_write(&mut state, cx, last), Poll::Ready(Ok(1))));
    assert!(matches!(replay.poll_flush(&mut state, cx), Poll::Ready(Ok(()))));
    assert!(matches!(replay.poll_read(&mut state, cx, &mut input), Poll::Ready(Ok(9))));
    assert_eq!(&input[..9], &[0, 0, 0, 4, 1, 0, 0, 0, 0]);
}

#[test]
fn public_entry_refuses_existing_budget_fixtures_beside_a_healthy_peer() {
    use crate::common::{connect, until, within};
    use ritsu_compat::HyperExecutor;
    use ritsu_http::{requests::{serve_requests, Protocol}, Error as HttpError, Event, Monitor, Stage};
    use std::sync::Mutex;

    mod fields {
        include!("../../../ritsu-http-proto/tests/common/field_budget_inputs.rs");
    }

    for case in ["FloodPing", "FloodSettings", "FloodReset", "FloodEmpty", "FloodRefused", "ContinuationLimit", "DecoderLimit"] {
        let rt = Runtime::new(1, 256).unwrap();
        let executor = HyperExecutor::new(rt.spawner());
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let clock = ritsu::time::TestClock::new();
        let replay_time = clock.now();
        let (mut wire, before_ack) = budget_replay();
        match case {
            "ContinuationLimit" => {
                for (i, len) in fields::CONTINUATION_PIECES.into_iter().enumerate() {
                    wire.frame(if i == 0 { 1 } else { 9 }, 0, 1, &[0; 16384][..len]);
                }
                wire.frame(9, 4, 1, &[]);
            }
            "DecoderLimit" => wire.frame(1, 5, 1, &fields::TOO_MANY_DECODED),
            name => {
                let spent = match name {
                    "FloodReset" => {
                        wire.frame(1, 4, 1, GET);
                        wire.frame(3, 0, 1, &[0; 4]);
                        1
                    }
                    "FloodRefused" => {
                        for id in (1..200).step_by(2) {
                            wire.frame(1, 4, id, GET);
                        }
                        wire.frame(1, 4, 201, GET);
                        1
                    }
                    "FloodEmpty" => {
                        wire.frame(1, 4, 1, GET);
                        0
                    }
                    "FloodSettings" => 1,
                    _ => 0,
                };
                // Preserve the original fixture's second empty DATA batch.
                let again = (name == "FloodEmpty").then(|| tests::acceptance::model_burst(name, 0));
                for (ty, id, body) in tests::acceptance::model_burst(name, spent).chain(again.into_iter().flatten()) {
                    wire.frame(ty, if ty == 1 { 4 } else { 0 }, id, body);
                }
            }
        }
        let fixture = Mutex::new(Some(wire));
        let start = CancellationToken::new();
        let gate = start.clone();
        let mut config = ServeConfig::default();
        config.connection.drain_timeout = Duration::from_millis(50);
        let (monitor, mut events) = Monitor::with_events(8);
        config.monitor = monitor.clone();
        let serve = serve_requests(listener, rt.spawner(), config, stop.clone(), move |tcp| {
            let io = fixture.lock().unwrap().take().map_or_else(|| ReplayIo::Network(tcp), |wire| {
                assert_eq!(ritsu::time::now(), replay_time, "the connection must use the replay clock");
                let gate = gate.clone();
                ReplayIo::Fixture {
                    io: wire,
                    start: Some(Box::pin(async move { gate.cancelled().await })),
                    before_ack: Some(before_ack),
                }
            });
            async move { Ok((io, Protocol::H2)) }
        }, |mut x| async move {
            if x.request().path() == "/probe" {
                x.respond(Response::text(Status::OK, "healthy")).await
            } else {
                std::future::pending::<Result<(), HttpError>>().await
            }
        });
        let (report, ()) = within(join(clock.scope(serve), async {
            let _fixture_seat = TcpStream::connect(addr).await.unwrap();
            until("fixture accepted", || monitor.stats().total_connections == 1).await;
            let mut healthy = connect(addr, &executor).await;
            start.cancel();
            let p99 = probe_neighbour(&mut healthy).await;
            eprintln!("{case} fixture transport: 32/32, p99={p99:?}");
            if case == "DecoderLimit" {
                assert!(matches!(events.recv().await, Some(Event::HeaderRejected { stream: 1, .. })));
            }
            let failure = events.recv().await;
            assert!(matches!(&failure, Some(Event::Failed {
                stage: Stage::Protocol, error: HttpError::Http2(Error::EnhanceYourCalm), ..
            })), "{case}: {failure:?}");
            clock.resume();
            stop.cancel();
        }));
        let report = report.unwrap();
        assert_eq!((report.accepted, report.failed), (2, 1), "{case}");
        assert!(report.running_handlers.is_empty(), "{report:?}");
    }
}

// The fixture transport above takes every byte at once and its frames arrive at
// one instant. These peers are real: time refills the allowances between reads,
// and a peer that does not read fills the kernel's buffers, which is the only
// way to the control queue.
#[test]
fn public_entry_ends_floods_from_real_sockets_beside_a_healthy_peer() {
    use crate::common::{connect, until, within};
    use ritsu_compat::HyperExecutor;
    use ritsu_http::{requests::{serve_requests, Protocol}, Error as HttpError, Event, Stage};

    for case in ["FloodPing", "FloodSettings", "FloodReset", "FloodEmpty", "FloodRefused",
        "FloodTiny", "QueuedControls", "ControlQueue"]
    {
        let rt = Runtime::new(1, 256).unwrap();
        let executor = HyperExecutor::new(rt.spawner());
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let mut config = ServeConfig::default();
        config.connection.drain_timeout = Duration::from_millis(50);
        let (monitor, mut events) = ritsu_http::Monitor::with_events(8);
        config.monitor = monitor.clone();
        let queue = matches!(case, "QueuedControls" | "ControlQueue");
        let serve = serve_requests(listener, rt.spawner(), config, stop.clone(),
            move |tcp| async move {
                if queue { tcp.set_send_buffer_size(4096)?; }
                Ok((tcp, Protocol::H2))
            }, move |mut x| async move {
                if x.request().path() == "/probe" {
                    return x.respond(Response::text(Status::OK, "healthy")).await;
                }
                if queue {
                    x.respond(Response::new(Status::OK).body(vec![7; MIB])).await?;
                }
                std::future::pending::<Result<(), HttpError>>().await
            });
        let (report, ()) = within(join(serve, async {
            let mut peer = TcpStream::connect(addr).await.unwrap();
            if queue { peer.set_recv_buffer_size(4096).unwrap(); }
            let mut healthy = connect(addr, &executor).await;
            let mut seen = Vec::new();
            while seen.len() < 9 || seen.len() < 9 + usize::from(seen[2]) {
                let mut byte = [0];
                assert_eq!(peer.read(&mut byte).await.unwrap(), 1);
                seen.push(byte[0]);
            }
            let flood = async {
                let mut wire = input(if queue { Controls } else { Idle });
                match case {
                    "FloodReset" => {
                        wire.frame(1, 4, 1, GET);
                        wire.frame(3, 0, 1, &[0; 4]);
                    }
                    "FloodEmpty" => wire.frame(1, 4, 1, GET),
                    "FloodRefused" => {
                        for id in (1..200).step_by(2) {
                            wire.frame(1, 4, id, GET);
                        }
                    }
                    "FloodTiny" => {
                        for _ in 0..3 * 4096 {
                            wire.frame(99, 0, 0, &[]);
                        }
                    }
                    _ => (),
                }
                if !queue && case != "FloodTiny" {
                    // Several times the burst, so that the refill cannot keep up.
                    for round in 0..4 {
                        for (ty, id, body) in tests::acceptance::model_burst(case, 0) {
                            if case != "FloodRefused" || round == 0 {
                                wire.frame(ty, if ty == 1 { 4 } else { 0 }, id, body);
                            } else {
                                wire.frame(ty, 4, id + 130 * round, body);
                            }
                        }
                    }
                }
                let bytes: Vec<_> = wire.input.iter().copied().collect();
                // The server may close before the last byte is out.
                let _ = peer.write_all(&bytes).await;
                wire
            };
            let (mut wire, mut p99) = join(flood, probe_neighbour(&mut healthy)).await;
            if queue {
                    // The 32 probes are over by then; the reply to the peer stays.
                    until("reply under way", || {
                        let stats = monitor.stats();
                        stats.total_requests > 32 && stats.requests == 1
                    }).await;
                    // Each round stays within every allowance, so only the
                    // number of replies that wait can end the connection.
                    let (rounds, resets) = if case == "QueuedControls" { (3, 48) } else { (8, 0) };
                    let mut id = 3;
                    for round in 0..rounds {
                        ritsu::time::sleep(Duration::from_millis(1100)).await;
                        // 72 replies after one mixed round, 96 after four of the
                        // others: both below the 128 places.
                        if round == if case == "QueuedControls" { 1 } else { 4 } {
                            assert_eq!(monitor.stats().failed, 0, "{case}");
                        }
                        if monitor.stats().failed != 0 {
                            break;
                        }
                        wire.input.clear();
                        for _ in 0..16 {
                            wire.frame(6, 0, 0, &[0; 8]);
                        }
                        for _ in 0..8 {
                            wire.frame(4, 0, 0, &[]);
                        }
                        for _ in 0..resets {
                            wire.frame(1, 5, id, &[]);
                            id += 2;
                        }
                        let bytes: Vec<_> = wire.input.iter().copied().collect();
                        let _ = peer.write_all(&bytes).await;
                        // The neighbour while the replies of the peer wait.
                        p99 = p99.max(probe_neighbour(&mut healthy).await);
                    }
            }
            eprintln!("{case} real socket: 32/32, p99={p99:?}");
            assert!(matches!(events.recv().await, Some(Event::Failed {
                stage: Stage::Protocol, error: HttpError::Http2(Error::EnhanceYourCalm), ..
            })), "{case}");
            drop(peer);
            stop.cancel();
        }));
        let report = report.unwrap();
        assert_eq!((report.accepted, report.failed), (2, 1), "{case}");
        assert!(report.running_handlers.is_empty(), "{report:?}");
    }
}

// A real socket can become writable again even if the peer never reads.
struct Gate<S> {
    io: S,
    blocked: bool,
}

impl<S: PollRead> PollRead for Gate<S> {
    fn poll_read(
        &mut self,
        s: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.io.poll_read(s, cx, dst)
    }
}

impl<S: PollWrite> PollWrite for Gate<S> {
    fn poll_write(
        &mut self,
        s: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.blocked {
            Poll::Pending
        } else {
            self.io.poll_write(s, cx, src)
        }
    }
    fn poll_write_vectored(
        &mut self,
        s: &mut PollState,
        cx: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        if self.blocked {
            Poll::Pending
        } else {
            self.io.poll_write_vectored(s, cx, src)
        }
    }
    fn poll_flush(&mut self, s: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.blocked {
            Poll::Pending
        } else {
            self.io.poll_flush(s, cx)
        }
    }
    fn poll_close_write(
        &mut self,
        s: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.io.poll_close_write(s, cx)
    }
}

// Stay below each rate limit while a non-reader fills the control queue.
async fn fill_controls<S, H, F>(
    d: &mut Driver<S>,
    handler: &Arc<H>,
    peer: &mut impl AsyncWrite,
    clock: &Clock,
) where
    S: PollRead + PollWrite,
    H: Fn(Endpoint) -> F + Send + Sync + 'static,
    F: std::future::Future<Output = Result<(), ()>> + Send + 'static,
{
    let mut wire = Socket::default();
    for i in 0..1000 {
        if d.wire.controls.len() == 128 {
            return;
        }
        if i % 50 == 0 {
            clock.advance(1000);
        }
        wire.input.clear();
        match i % 10 {
            0 => wire.frame(4, 0, 0, &[]),
            1 | 2 => wire.frame(6, 0, 0, &[0; 8]),
            _ => wire.frame(1, 5, 2 * i + 3, &[]),
        }
        send(peer, wire.input.make_contiguous()).await;
        loop {
            let result = poll_fn(|cx| Poll::Ready(d.turn(cx, clock.now(), handler))).await;
            assert!(d.wire.controls.len() <= 128);
            if result == Err(FULL) {
                assert_eq!(d.wire.controls.len(), 128);
                return;
            }
            result.unwrap();
            if d.frames == 1 {
                break;
            }
            ritsu::coop::yield_now().await;
        }
    }
    assert_eq!(d.wire.controls.len(), 128);
}

async fn exercise(
    rt: &Runtime,
    case: Case,
    mut peer: impl AsyncRead + AsyncWrite,
    io: impl PollRead + PollWrite,
) {
    let server = Arc::<Server>::default();
    let io = Gate { io, blocked: false };
    let mut d = Driver::new(io, rt.spawner(), server.clone(), 1).unwrap();
    let base = server.0.load(Relaxed);
    let clock = Clock::default();
    let stop = CancellationToken::new();
    let config = ServeConfig::default();
    let grace = config.grace.as_millis() as u64;
    let drain = config.connection.drain_timeout.as_millis() as u64;
    let handler = Arc::new(move |mut x: Endpoint| async move {
        if matches!(case, Queued | Blocked | Controls) {
            let size = if case == Queued { CHUNK } else { MIB };
            x.respond(
                Response::new(Status::OK).body(vec![1; size]),
                Headers::new(),
            )
            .await
        } else {
            reply(x).await
        }
    });
    // Put the server SETTINGS on the wire before the client's ACK.
    poll_fn(|cx| Poll::Ready(d.turn(cx, 0, &handler)))
        .await
        .unwrap();
    let mut wire = input(case);
    let mut frames = 0;
    let mut remaining = wire.input.len();
    if case != WrongProtocol {
        let receive = async {
            while remaining != 0 {
                let start = if d.wire.pos == d.wire.end {
                    0
                } else {
                    d.wire.pos
                };
                poll_fn(|cx| {
                    let again = d.turn(cx, 0, &handler).unwrap();
                    if again {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
                remaining -= d.wire.pos - start;
                frames += d.frames;
                assert!(d.frames <= 32 && d.tasks.len() <= 127);
                assert!(d.budget.used.load(Relaxed) <= 16 * MIB);
                assert!(d.budget.output.load(Relaxed) <= MIB);
                ritsu::coop::yield_now().await;
            }
        };
        join(send(&mut peer, wire.input.make_contiguous()), receive).await;
    }
    wire.input.clear();
    let expected = match case {
        Preface | Partial | Block | Idle => {
            let limit = if case == Idle { 60000 } else { 10000 };
            assert!(d.tasks.is_empty());
            poll_fn(|cx| Poll::Ready(d.turn(cx, limit - 1, &handler)))
                .await
                .unwrap();
            clock.advance(limit);
            // A partial preface also leaves our SETTINGS unacknowledged.
            match case {
                Preface => Err(Error::SettingsTimeout),
                Idle => Ok(()),
                _ => Err(FULL),
            }
        }
        Tiny => {
            assert_eq!(frames, 4098);
            assert_eq!(server.0.load(Relaxed), base);
            wire.frame(99, 0, 0, &[]);
            Err(FULL)
        }
        WrongProtocol => {
            wire.input
                .extend(b"GET / HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: h2c\r\n\r\n");
            Err(Error::Protocol)
        }
        Fatal | Drain => {
            wire.frame(0, 1, 0, b"bad");
            for id in 0..3000 {
                wire.frame(1, 5, 2 * id + 1, GET);
            }
            Err(Error::Protocol)
        }
        HalfClose | Reset | Truncate => {
            assert_eq!(d.tasks.len(), 1);
            assert!(server.0.load(Relaxed) > base);
            if case == HalfClose {
                peer.close_write().await.unwrap();
            } else {
                // Read through the SETTINGS ACK so that unread data cannot turn FIN into RST.
                if case == Truncate {
                    let mut buf = [0; 1024];
                    while !wire.out.ends_with(&[0, 0, 0, 4, 1, 0, 0, 0, 0]) {
                        let n = peer.read(&mut buf).await.unwrap();
                        assert_ne!(n, 0);
                        wire.out.extend(&buf[..n]);
                    }
                }
                drop(peer);
            }
            assert_eq!(
                d.run(clock, stop, config, handler).await,
                (Err(Error::Cancel), 0)
            );
            assert_eq!(server.0.load(Relaxed), 0);
            return;
        }
        Queued | Blocked | Controls => {
            let count = if case == Queued { 100 } else { 1 };
            assert_eq!(d.tasks.len(), count);
            loop {
                let again = poll_fn(|cx| Poll::Ready(d.turn(cx, 0, &handler)))
                    .await
                    .unwrap();
                assert!(d.budget.used.load(Relaxed) <= 16 * MIB);
                assert!(d.budget.output.load(Relaxed) <= MIB);
                if case == Queued && d.queued_data() == count * CHUNK {
                    assert!(server.0.load(Relaxed) >= base + count * (32 * 1024 + 10 * 1024 - 256));
                    assert_eq!(d.budget.output.load(Relaxed), count * CHUNK);
                    break;
                }
                if case != Queued && !again && (d.wire.dirty || d.wire.pending() != 0) {
                    d.wire.io.blocked = true;
                    break;
                }
                ritsu::coop::yield_now().await;
            }
            if case != Queued {
                if case == Controls {
                    fill_controls(&mut d, &handler, &mut peer, &clock).await;
                } else {
                    clock.advance(30000);
                }
                assert_eq!(
                    poll_fn(|cx| Poll::Ready(d.turn(cx, clock.now(), &handler))).await,
                    Err(FULL)
                );
                drop(peer);
                assert_eq!(d.run(clock, stop, config, handler).await, (Err(FULL), 0));
                assert_eq!(server.0.load(Relaxed), 0);
                return;
            }
            wire.frame(3, 0, 1, &[0; 4]);
            send(&mut peer, wire.input.make_contiguous()).await;
            poll_fn(|cx| {
                let again = d.turn(cx, 0, &handler).unwrap();
                if d.queued_data() < count * CHUNK {
                    Poll::Ready(())
                } else {
                    if again {
                        cx.waker().wake_by_ref();
                    }
                    Poll::Pending
                }
            })
            .await;
            assert_eq!(d.budget.output.load(Relaxed), (count - 1) * CHUNK);
            drop(peer);
            assert_eq!(
                d.run(clock, stop, config, handler).await,
                (Err(Error::Cancel), 0)
            );
            assert_eq!(server.0.load(Relaxed), 0);
            return;
        }
        NoAlpn => unreachable!(),
        Shutdown | Grace => {
            assert_eq!(d.tasks.len(), 1);
            stop.cancel();
            if case == Grace {
                Err(Error::Cancel)
            } else {
                Ok(())
            }
        }
    };
    let run = d.run(clock.clone(), stop, config, handler);
    let client = async {
        send(&mut peer, wire.input.make_contiguous()).await;
        let mut buf = [0; 4096];
        let mut stopping = matches!(case, Shutdown | Grace);
        loop {
            let n = peer.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            wire.out.extend(&buf[..n]);
            // GOAWAY(NO_ERROR) with a cut of 1, possibly split across reads.
            if stopping
                && wire
                    .out
                    .ends_with(&[0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0])
            {
                if case == Grace {
                    clock.advance(grace);
                    return;
                }
                stopping = false;
                wire.frame(1, 5, 3, GET);
                wire.frame(0, 1, 1, b"done");
                send(&mut peer, wire.input.make_contiguous()).await;
            }
        }
        if case == Drain {
            clock.advance(drain - 1);
            ritsu::coop::yield_now().await;
            // An aborted child may still hold its head until join.
            assert!(server.0.load(Relaxed) >= base);
            clock.advance(1);
        } else {
            peer.close_write().await.unwrap();
        }
        let frames = wire.frames();
        let ends: Vec<_> = frames.iter().filter(|f| f.0 == 7).collect();
        assert_eq!(ends.len(), 1);
        assert_eq!(
            ends[0].3[4..],
            (expected.err().unwrap_or(Error::NoError) as u32).to_be_bytes()
        );
        let data: Vec<_> = frames.iter().filter(|f| f.0 == 0 || f.0 == 1).collect();
        if case == Shutdown {
            assert_eq!(data.len(), 2);
            assert_eq!(*data[1], (0, 1, 1, &b"hello"[..]));
        } else {
            assert!(data.is_empty());
        }
    };
    assert_eq!(join(run, client).await.0, (expected, 0));
    assert_eq!(server.0.load(Relaxed), 0);
}
