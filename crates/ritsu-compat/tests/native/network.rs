use super::*;
use crate::common::bind;
use mail::{Server, CHUNK, MIB};
use ritsu::{
    future::join,
    io::{AsyncRead, AsyncWrite, TcpStream},
    time::timeout,
};
use std::sync::atomic::Ordering::Relaxed;
use tests::Socket;
#[path = "../common/tls.rs"]
mod tls;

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
            let head = tests::acceptance::full_head();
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
            Err(if case == Preface {
                Error::SettingsTimeout
            } else {
                FULL
            })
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
                    assert!(server.0.load(Relaxed) >= base + count * 65536);
                    assert_eq!(d.budget.output.load(Relaxed), count * CHUNK);
                    break;
                }
                if case != Queued && !again && (d.wire.dirty || !d.wire.codec.pending().is_empty())
                {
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
