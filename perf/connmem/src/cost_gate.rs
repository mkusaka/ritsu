//! Fixed-turn workloads; costgate.py brackets native counts at the same window.
#[cfg(costgate_clock)]
#[path = "cost_gate_clock.rs"]
mod fixed_clock;
#[path = "../../../crates/ritsu-tls/tests/common/mod.rs"]
mod tls_fixture;

use ritsu::{
    channel::{broadcast, mpsc},
    future::{join, select, try_join, Either},
    io::{AsyncRead, AsyncWrite, PollRead, PollState, PollWrite, Transfer},
    sync::{Mutex, Notify, Semaphore},
    time::{self, TestClock},
};
use ritsu_http::{proto::Status, Response, ServerConnection};
use ritsu_http_proto::h2::{
    frame::{Codec, PREFACE},
    streams::{Action, Fields, Streams},
};
use ritsu_tls::{Acceptor, Connector};
use std::{
    future::{pending, poll_fn, ready, Future},
    hint::black_box,
    io,
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};

const PAYLOAD: &[u8; 4] = b"test";
const FRAME: &[u8] = b"\x82\x84\x01\x02\x03\x04ugpp";
const STEP: Duration = Duration::from_secs(1);
const ONE: &[u8] = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
const TEN: &[u8] = b"GET / HTTP/1.1\r\nHost: localhost\r\nX-A: a\r\nX-B: b\r\nX-C: c\r\nX-D: d\r\nX-E: e\r\nX-F: f\r\nX-G: g\r\nX-H: h\r\nX-I: i\r\n\r\n";
const BODY: &[u8] = b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\ntest";

// Fixed reads with no wall-clock arrival or peer thread. The output is reserved
// before I/O and checked outside the transport, not timed by the peer.
struct Wire<'a> {
    bytes: &'static [u8],
    offset: usize,
    remaining: usize,
    out: &'a mut Vec<u8>,
}
impl AsyncRead for Wire<'_> {
    async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        Ok(self.read_now(dst))
    }
}
impl Wire<'_> {
    fn read_now(&mut self, dst: &mut [u8]) -> usize {
        if self.remaining == 0 {
            return 0;
        }
        let src = &self.bytes[self.offset..];
        let count = src.len().min(dst.len());
        dst[..count].copy_from_slice(&src[..count]);
        self.offset += count;
        if self.offset == self.bytes.len() {
            self.remaining -= 1;
            self.offset = 0;
        }
        count
    }
}
impl PollRead for Wire<'_> {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(self.read_now(dst)))
    }
}
impl AsyncWrite for Wire<'_> {
    async fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        self.out.extend_from_slice(src);
        Ok(src.len())
    }
}
impl PollWrite for Wire<'_> {
    fn poll_write(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.out.extend_from_slice(src);
        Poll::Ready(Ok(src.len()))
    }
    fn poll_write_vectored(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let before = self.out.len();
        for part in src {
            self.out.extend_from_slice(part);
        }
        Poll::Ready(Ok(self.out.len() - before))
    }
    fn poll_close_write(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

async fn http(bytes: &'static [u8], remaining: usize, out: &mut Vec<u8>) {
    ServerConnection::new(
        Wire {
            bytes,
            offset: 0,
            remaining,
            out,
        },
        Default::default(),
    )
    .run(&|mut exchange| async move {
        if bytes == BODY {
            let mut body = [0; 4];
            assert_eq!(exchange.read(&mut body).await?, 4);
            assert_eq!(&body, PAYLOAD);
        }
        // Keep wall-clock Date cache refreshes out of this fixture.
        let response = Response::new(Status::OK)
            .header("Date", "Thu, 01 Jan 1970 00:00:00 GMT")
            .unwrap();
        exchange.respond(response).await
    })
    .await
    .unwrap();
    assert_eq!(
        out.windows(b"HTTP/1.1 200 ".len())
            .filter(|x| *x == b"HTTP/1.1 200 ")
            .count(),
        remaining
    );
    out.clear();
}

struct H2(Codec, Streams);
impl H2 {
    fn new() -> Self {
        let mut codec = Codec::new();
        assert!(codec.advance(codec.pending().len()));
        let mut streams = Streams::new(1);
        streams.settings_written();
        assert_eq!(codec.receive(PREFACE).0, PREFACE.len());
        let (_, frame) = codec.receive(b"\0\0\0\x04\0\0\0\0\0");
        assert!(matches!(
            streams.receive(frame.unwrap().unwrap(), true),
            Ok((Action::Ack, None))
        ));
        codec.send(4, 1, 0, &[]).unwrap();
        assert!(codec.advance(codec.pending().len()));
        streams.control_sent();
        let (_, ack) = codec.receive(b"\0\0\0\x04\x01\0\0\0\0\0");
        streams.receive(ack.unwrap().unwrap(), true).unwrap();
        Self(codec, streams)
    }
    fn stream(&mut self, id: u32) {
        let mut request = *b"\0\0\x0e\x01\x05\0\0\0\0\x82\x86\x84\x01\x09localhost";
        request[5..9].copy_from_slice(&id.to_be_bytes());
        let (read, frame) = self.0.receive(&request);
        assert_eq!(read, request.len());
        let (Action::Open(key, true), Some(Fields::Head(head))) =
            self.1.receive(frame.unwrap().unwrap(), true).unwrap()
        else {
            panic!("request did not open a stream")
        };
        // Drop the known request head inside the window, not the generic result.
        drop(head);
        assert_eq!(key.id(), id);
        self.0.send(1, 5, id, &[0x88]).unwrap();
        assert_eq!(
            self.0.pending(),
            &[0, 0, 1, 1, 5, request[5], request[6], request[7], request[8], 0x88]
        );
        assert!(self.0.advance(10));
        assert!(self.1.commit(key, 0, true));
    }
}

#[inline(never)]
fn gate_window(f: impl FnOnce()) {
    f();
    black_box(());
}

fn measure(f: impl FnOnce()) {
    let mut stdout = io::stdout().lock();
    use io::Write;
    writeln!(stdout, "costgate:start").unwrap();
    stdout.flush().unwrap();
    #[cfg(feature = "cost-counts")]
    let before = super::counts::heap();
    gate_window(f);
    #[cfg(feature = "cost-counts")]
    let after = super::counts::heap();
    writeln!(stdout, "costgate:end").unwrap();
    #[cfg(feature = "cost-counts")]
    for (unit, value) in [
        ("allocations", after.allocations - before.allocations),
        ("reallocations", after.reallocations - before.reallocations),
        ("bytes", after.bytes - before.bytes),
    ] {
        writeln!(stdout, "count,{unit},{value}").unwrap();
    }
}

enum Owner {
    Fixed(ritsu::LocalExecutor),
    Moving(ritsu_core_proto::LocalExecutor),
}
impl Owner {
    fn run<F: Future>(&self, future: F) -> F::Output {
        match self {
            Self::Fixed(owner) => owner.run_until(future),
            Self::Moving(owner) => owner.run_until(future),
        }
    }
    async fn spawn(&self, i: usize) -> usize {
        match self {
            Self::Fixed(owner) => owner
                .spawn_local(async move { black_box(i) })
                .await
                .unwrap(),
            Self::Moving(owner) => owner
                .spawn_local(async move { black_box(i) })
                .await
                .unwrap(),
        }
    }
}

pub fn run(core: &str, name: &str, n: usize) {
    #[cfg(costgate_clock)]
    fixed_clock::install();
    let owner = match core {
        "ritsu" => Owner::Fixed(ritsu::LocalExecutor::new()),
        "proto-lazy" => Owner::Moving(ritsu_core_proto::LocalExecutor::new()),
        _ => panic!("unsupported cost gate core"),
    };
    let control = std::env::var("COST_GATE_CONTROL").is_ok_and(|value| value == name);
    let clock = TestClock::new();
    match name {
        "h1-first-1" | "h1-first-10" | "h1-first-body" | "h1-reuse-1" | "h1-reuse-10"
        | "h1-reuse-body" => {
            let bytes = if name.ends_with("-1") {
                ONE
            } else if name.ends_with("-10") {
                TEN
            } else {
                BODY
            };
            let mut out = Vec::with_capacity(n * 512);
            owner.run(http(bytes, 1, &mut out));
            measure(|| {
                clock.enter(|| {
                    owner.run(async {
                        if name.starts_with("h1-first") {
                            for _ in 0..n {
                                http(bytes, 1, &mut out).await;
                            }
                        } else {
                            http(bytes, n, &mut out).await;
                        }
                    })
                })
            });
        }
        "h2-stream" => {
            let mut h2 = H2::new();
            h2.stream(1);
            measure(|| {
                owner.run(async {
                    for i in 1..=n {
                        h2.stream(2 * i as u32 + 1);
                    }
                })
            });
        }
        "echo-script" | "ws-message" => {
            let mut out = Vec::with_capacity(n * 6);
            let wire = Wire {
                bytes: if name == "ws-message" { FRAME } else { PAYLOAD },
                offset: 0,
                remaining: n,
                out: &mut out,
            };
            measure(|| {
                clock.enter(|| {
                    owner.run(async {
                        if name == "ws-message" {
                            let mut ws = ritsu_ws::WebSocket::new(
                                wire,
                                ritsu_ws::frame::Role::Server,
                                Default::default(),
                                vec![],
                            )
                            .unwrap();
                            for _ in 0..n {
                                let Some(ritsu_ws::Message::Binary(bytes)) =
                                    ws.recv().await.unwrap()
                                else {
                                    panic!("no message")
                                };
                                assert_eq!(bytes.as_slice(), PAYLOAD);
                                ws.send(bytes.as_slice()).await.unwrap();
                            }
                        } else {
                            let mut wire = wire;
                            for _ in 0..n {
                                let mut bytes = [0; 4];
                                Transfer::new(&mut bytes[..])
                                    .read_exact(&mut wire)
                                    .await
                                    .unwrap();
                                assert_eq!(&bytes, PAYLOAD);
                                Transfer::new(&bytes[..])
                                    .write_all(&mut wire)
                                    .await
                                    .unwrap();
                                if control {
                                    black_box(std::fs::metadata(".").unwrap());
                                }
                            }
                        }
                    })
                })
            });
            let expected: &[u8] = if name == "ws-message" {
                b"\x82\x04test"
            } else {
                PAYLOAD
            };
            assert_eq!(out.len(), n * expected.len());
            assert!(out
                .chunks_exact(expected.len())
                .all(|part| part == expected));
        }
        "tls-record" => {
            let authority = tls_fixture::Authority::new();
            let connector = Connector::new(Arc::new(authority.client()));
            let acceptor = Acceptor::new(Arc::new(authority.server("localhost")));
            let (left, right) =
                tls_fixture::pipe(64 * 1024, tls_fixture::SMOOTH, tls_fixture::SMOOTH);
            let (mut client, mut server) = owner
                .run(try_join(
                    connector.connect(tls_fixture::name("localhost"), left),
                    acceptor.accept(right),
                ))
                .unwrap();
            let mut record = async || {
                Transfer::new(&PAYLOAD[..])
                    .write_all(&mut server)
                    .await
                    .unwrap();
                server.flush().await.unwrap();
                let mut read = [0; 4];
                Transfer::new(&mut read[..])
                    .read_exact(&mut client)
                    .await
                    .unwrap();
                assert_eq!(&read, PAYLOAD);
            };
            owner.run(record());
            measure(|| {
                owner.run(async {
                    for _ in 0..n {
                        record().await;
                    }
                })
            });
        }
        "timer-arm" | "timer-cancel" | "timer-fire" => match owner {
            Owner::Fixed(_) => timers(&owner, &clock, || time::Timer::after(STEP), name, n),
            Owner::Moving(_) => timers(
                &owner,
                &clock,
                || ritsu_core_proto::time::sleep(STEP),
                name,
                n,
            ),
        },
        "file-read" => {
            let fs = ritsu::fs::FileSystem::new(1, 1).unwrap();
            let path = std::env::var_os("COST_GATE_FILE").unwrap();
            let read = async || assert_eq!(fs.read(&path).await.unwrap(), PAYLOAD);
            owner.run(read());
            measure(|| {
                owner.run(async {
                    for _ in 0..n {
                        read().await;
                    }
                })
            });
            fs.shutdown();
        }
        _ => {
            let (tx, mut rx) = mpsc::bounded(1);
            let (send, mut a) = broadcast::channel(1);
            let mut b = send.subscribe();
            let sem = Semaphore::new(1);
            let mutex = Mutex::new(0);
            let notify = Notify::new();
            let atomic = AtomicUsize::new(0);
            let shared = Arc::new(42);
            measure(|| {
                clock.enter(|| owner.run(async {
                for i in 0..n {
                    match name {
                        "spawn" => assert_eq!(owner.spawn(i).await, i),
                        "wake" => ritsu::coop::yield_now().await,
                        "lock" => assert_eq!(*mutex.lock().await, 0),
                        "channel" => {
                            tx.send(black_box(i)).await.unwrap();
                            assert_eq!(rx.recv().await.unwrap(), i);
                            if control { black_box(Arc::clone(black_box(&shared))); }
                        }
                        "select" => assert!(matches!(select(ready(black_box(i)), pending::<()>()).await, Either::Left((v, _)) if v == i)),
                        "join" => {
                            assert_eq!(join(ready(black_box(i)), ready(black_box(i))).await, (i, i));
                            if control { black_box(Box::new(black_box(i))); }
                        }
                        "timeout" => assert_eq!(time::timeout(STEP, ready(black_box(i))).await.unwrap(), i),
                        "semaphore" => drop(sem.acquire().await),
                        "notify" => {
                            let mut wait = pin!(notify.notified());
                            first_poll(wait.as_mut()).await;
                            notify.notify_one();
                            wait.await;
                            if control { black_box(&atomic).fetch_add(1, Relaxed); }
                        }
                        "broadcast" => {
                            assert_eq!(send.send(black_box(i)).unwrap(), 2);
                            assert_eq!((*a.recv().await.unwrap(), *b.recv().await.unwrap()), (i, i));
                        }
                        _ => panic!("unknown cost gate operation {name}"),
                    }
                }
            }))
            });
        }
    }
}

async fn first_poll(timer: std::pin::Pin<&mut impl Future>) {
    let mut timer = timer;
    poll_fn(|cx| {
        assert!(timer.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
}

fn timers<F: Future + Unpin>(
    owner: &Owner,
    clock: &TestClock,
    make: impl Fn() -> F,
    name: &str,
    n: usize,
) {
    clock.enter(|| {
        let mut timers: Vec<_> = (0..n).map(|_| Some(make())).collect();
        let arm = |timers: &mut [Option<F>]| {
            owner.run(async {
                for timer in timers {
                    first_poll(std::pin::Pin::new(timer.as_mut().unwrap())).await;
                }
            })
        };
        if name == "timer-arm" {
            measure(|| arm(&mut timers));
        } else {
            arm(&mut timers);
            measure(|| {
                if name == "timer-cancel" {
                    for timer in &mut timers {
                        drop(timer.take());
                    }
                } else {
                    clock.advance(STEP);
                    owner.run(async {
                        for timer in &mut timers {
                            poll_fn(|cx| {
                                assert!(std::pin::Pin::new(timer.as_mut().unwrap())
                                    .poll(cx)
                                    .is_ready());
                                Poll::Ready(())
                            })
                            .await;
                        }
                    });
                }
            });
        }
    });
}

#[test]
fn scripted_operations_complete_on_both_owners() {
    for core in ["ritsu", "proto-lazy"] {
        for op in [
            "spawn",
            "wake",
            "lock",
            "channel",
            "h1-first-1",
            "h1-first-10",
            "h1-first-body",
            "h1-reuse-1",
            "h1-reuse-10",
            "h1-reuse-body",
            "h2-stream",
            "ws-message",
            "tls-record",
            "timer-arm",
            "timer-cancel",
            "timer-fire",
            "select",
            "join",
            "timeout",
            "semaphore",
            "notify",
            "broadcast",
            "echo-script",
        ] {
            run(core, op, 3);
        }
    }
}
