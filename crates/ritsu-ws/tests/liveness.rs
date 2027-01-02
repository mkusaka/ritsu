//! Every wait ends when the connection does, and no direction starves.
mod common;
use common::{pipe, run, End, ReadEnd, Shape, WriteEnd, WIDE};
use ritsu::{
    future::{join, race},
    io::{AsyncRead, AsyncWrite, Transfer},
    time::{sleep, timeout, TestClock},
};
use ritsu_ws::{
    frame::{Decoder, Event, Limits, Role},
    Config, Error, Message, Receiver, Sender, WebSocket,
};
use std::{
    cell::Cell,
    future::{poll_fn, Future},
    io,
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::Poll,
    time::{Duration, Instant},
};

const SMALL: Shape = Shape {
    capacity: 16,
    step: 16,
    stutter: false,
};
const SHORT: Duration = Duration::from_millis(50);
const BIG: [u8; 1000] = [0; 1000];

fn quiet() -> Config {
    let mut config = Config::default();
    config.close_timeout = SHORT;
    config.ping_interval = None;
    config.idle_timeout = None;
    config.message_timeout = None;
    config.send_timeout = None;
    config
}
fn server(shape: Shape, config: Config) -> (End, WebSocket<End>) {
    let (peer, end) = pipe(shape);
    let socket = WebSocket::new(end, Role::Server, config, vec![]).unwrap();
    (peer, socket)
}
type Halves = (Receiver<ReadEnd, WriteEnd>, Sender<WriteEnd>);
fn divided(shape: Shape, config: Config) -> (End, Halves) {
    let (peer, socket) = server(shape, config);
    (peer, socket.into_split(End::split))
}
async fn feed(peer: &mut End, bytes: &[u8]) {
    Transfer::new(bytes).write_all(peer).await.unwrap();
}
/// An unmasked key keeps the literal frames readable.
const TEXT: &[u8] = b"\x81\x82\0\0\0\0hi";
const CLOSE: &[u8] = b"\x88\x80\0\0\0\0";

fn is_text(message: Option<Message>) -> bool {
    message == Some(Message::Text("hi".into()))
}

#[test]
fn close_timeout_holds_while_output_is_blocked() {
    // H1. The receiver already waits with the writer when the close starts.
    for by_sender in [true, false] {
        let (_peer, (mut rx, mut tx)) = divided(SMALL, quiet());
        run(async {
            tx.queue(&BIG[..]).unwrap();
            if by_sender {
                let close = async {
                    sleep(Duration::from_millis(5)).await;
                    tx.close(None).await
                };
                let (received, closed) = join(rx.recv(), close).await;
                assert!(matches!(received, Err(Error::CloseTimeout)), "{received:?}");
                let ended = matches!(closed, Err(Error::CloseTimeout | Error::Closed));
                assert!(ended, "{closed:?}");
            } else {
                let (closed, sent) = join(rx.close(None), tx.flush()).await;
                assert!(matches!(closed, Err(Error::CloseTimeout)), "{closed:?}");
                assert!(sent.is_err());
            }
        });
    }
    // Without a receive, the sender alone observes the limit.
    let (_peer, (_rx, mut tx)) = divided(SMALL, quiet());
    run(async {
        tx.queue(&BIG[..]).unwrap();
        assert!(matches!(tx.close(None).await, Err(Error::CloseTimeout)));
    });
    // The same for an undivided connection.
    let (_peer, mut socket) = server(SMALL, quiet());
    run(async {
        socket.queue(&BIG[..]).unwrap();
        socket.start_close(None);
        assert!(matches!(socket.flush().await, Err(Error::CloseTimeout)));
    });
}

#[test]
fn a_blocked_sender_learns_how_the_connection_ended() {
    // H2. The peer never reads, so only the receiver can notice the end.
    enum How {
        PeerClose,
        Violation,
        Eof,
        Idle,
        Drop,
    }
    for lease in [false, true] {
        for end in [
            How::PeerClose,
            How::Violation,
            How::Eof,
            How::Idle,
            How::Drop,
        ] {
            let mut config = quiet();
            config.idle_timeout = matches!(end, How::Idle).then_some(SHORT);
            let (mut peer, (mut rx, mut tx)) = divided(SMALL, config);
            run(async {
                let send = async {
                    if lease {
                        // The receiver takes the writer first.
                        tx.queue(&BIG[..]).unwrap();
                        sleep(Duration::from_millis(5)).await;
                        tx.flush().await
                    } else {
                        tx.send(&BIG[..]).await
                    }
                };
                let receive = async {
                    let stop = async {
                        sleep(Duration::from_millis(10)).await;
                        match end {
                            How::PeerClose => feed(&mut peer, CLOSE).await,
                            How::Violation => feed(&mut peer, b"\xff").await,
                            How::Eof => peer.writer.finish(),
                            How::Idle | How::Drop => {}
                        }
                    };
                    if matches!(end, How::Drop) {
                        assert!(timeout(SHORT, rx.recv()).await.is_err());
                    } else {
                        let _ = join(rx.recv(), stop).await;
                    }
                    drop(rx);
                };
                let (sent, ()) = join(send, receive).await;
                let ended = matches!(sent, Err(Error::Closed | Error::CloseTimeout));
                assert!(ended, "{sent:?}");
            });
        }
    }
}

#[test]
fn constant_output_neither_hides_nor_starves_input() {
    // L1. Input arrived in time, but the limit passed before the receive.
    for idle in [Some(Duration::from_millis(2)), None] {
        let mut config = quiet();
        config.idle_timeout = idle;
        let (mut peer, (mut rx, mut tx)) = divided(WIDE, config);
        let mut drain = std::mem::replace(&mut peer.reader, pipe(WIDE).0.split().0);
        run(async {
            feed(&mut peer, TEXT).await;
            sleep(Duration::from_millis(5)).await;
            let sent = Cell::new(0);
            let busy = async {
                loop {
                    if idle.is_some() {
                        // Leave the frames to the receiver.
                        tx.queue(&[0; 10][..]).unwrap();
                        ritsu::coop::yield_now().await;
                        continue;
                    }
                    for _ in 0..100 {
                        tx.queue(&[0; 10][..]).unwrap();
                        tx.flush().await.unwrap();
                        sent.set(sent.get() + 1);
                    }
                    ritsu::coop::yield_now().await;
                }
            };
            let discard = async {
                let mut buffer = [0; 4096];
                loop {
                    drain.read(&mut buffer).await.unwrap();
                }
            };
            let receive = async { assert!(is_text(rx.recv().await.unwrap())) };
            race(race(busy, discard), receive).await;
            assert!(sent.get() < 1_000, "input waited for {} sends", sent.get());
        });
    }
}

#[test]
fn a_late_close_still_reads_and_writes_once() {
    // L2. The application was busy for longer than the close timeout.
    for split in [false, true] {
        for reply in [false, true] {
            let mut config = quiet();
            config.close_timeout = Duration::from_millis(5);
            let (mut peer, mut socket) = server(WIDE, config);
            run(async {
                feed(&mut peer, TEXT).await;
                if reply {
                    feed(&mut peer, CLOSE).await;
                }
                socket.start_close(None);
                sleep(Duration::from_millis(15)).await;
                let (first, last) = if split {
                    let (mut rx, _tx) = socket.into_split(End::split);
                    (rx.recv().await, rx.recv().await)
                } else {
                    (socket.recv().await, socket.recv().await)
                };
                assert!(is_text(first.unwrap()));
                if reply {
                    assert_eq!(last.unwrap(), None);
                } else {
                    assert!(matches!(last, Err(Error::CloseTimeout)));
                }
                let mut bytes = [0; 2];
                Transfer::new(&mut bytes[..])
                    .read_exact(&mut peer)
                    .await
                    .unwrap();
                assert_eq!(&bytes, b"\x88\x00");
            });
        }
    }
}

#[test]
fn a_delivered_message_is_not_reported_as_failed() {
    // L3. A caller that sees an error here would send a duplicate.
    let (mut peer, (mut rx, mut tx)) = divided(WIDE, quiet());
    run(async {
        feed(&mut peer, CLOSE).await;
        tx.queue("once").unwrap();
        assert_eq!(rx.recv().await.unwrap(), None);
        tx.flush().await.unwrap();
        tx.close(None).await.unwrap();
        assert!(matches!(tx.send("more").await, Err(Error::Closed)));
        let mut decoder = Decoder::new(Role::Client, Limits::default());
        let mut bytes = [0; 64];
        let count = peer.read(&mut bytes).await.unwrap();
        let (_, event) = decoder.decode(&mut bytes[..count]).unwrap();
        assert_eq!(event, Some(Event::Message(Message::Text("once".into()))));
    });
    // An undelivered one is.
    let (peer, (mut rx, mut tx)) = divided(SMALL, quiet());
    run(async {
        tx.queue(&BIG[..]).unwrap();
        let End { reader, writer } = peer;
        drop(writer);
        assert!(matches!(rx.recv().await, Err(Error::Eof)));
        assert!(matches!(tx.flush().await, Err(Error::Closed)));
        drop(reader);
    });
}

#[test]
fn send_checks_admission_again_after_a_flush_reads_close() {
    let mut config = quiet();
    config.write_buffer = 1;
    config.close_timeout = Duration::from_secs(1);
    let (mut peer, mut socket) = server(SMALL, config);
    run(async {
        feed(&mut peer, CLOSE).await;
        socket.queue(&BIG[..]).unwrap();
        {
            let mut send = std::pin::pin!(socket.send("not accepted"));
            assert!(common::poll_times(1, send.as_mut()).await.is_none());
            // Let the blocked write's slice expire before the peer drains it.
            sleep(Duration::from_millis(25)).await;
            assert!(common::poll_times(1, send.as_mut()).await.is_none());
            let mut bytes = [0; BIG.len() + 6];
            let (result, drained) =
                join(send, Transfer::new(&mut bytes[..]).read_exact(&mut peer)).await;
            assert!(matches!(result, Err(Error::Closed)));
            drained.unwrap();
            assert_eq!(&bytes[..4], b"\x82\x7e\x03\xe8");
            assert_eq!(&bytes[4..4 + BIG.len()], &BIG);
            assert_eq!(&bytes[4 + BIG.len()..], b"\x88\x00");
        }
        assert_eq!(socket.accepted(), 1);
    });
}

#[test]
fn buffered_receive_keeps_the_checkpoint_and_unread_suffix() {
    let (_peer, end) = pipe(SMALL);
    let binary = b"\x82\x81\0\0\0\0x";
    let mut socket = WebSocket::new(end, Role::Server, quiet(), [TEXT, binary].concat()).unwrap();
    run(async {
        for _ in 1..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::checkpoint().await;
        }
        let first = common::poll_times(1, socket.recv()).await.unwrap().unwrap();
        assert!(is_text(first));
        assert!(common::poll_times(1, socket.recv()).await.is_none());
        let second = common::poll_times(1, socket.recv()).await.unwrap().unwrap();
        assert_eq!(second, Some(Message::Binary(vec![b'x'])));
    });
}

#[test]
fn ready_flush_keeps_the_checkpoint_and_resumes_after_cancellation() {
    #[derive(Default)]
    struct Unbuffered(Vec<u8>);
    impl AsyncRead for Unbuffered {
        async fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            std::future::pending().await
        }
    }
    impl AsyncWrite for Unbuffered {
        async fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
    }
    let mut socket = WebSocket::new(
        Unbuffered::default(),
        Role::Server,
        Config::default(),
        vec![],
    )
    .unwrap();
    run(async {
        socket.queue("one").unwrap();
        // Use the last unit to write; delivery still has a checkpoint and can be cancelled.
        for _ in 1..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::checkpoint().await;
        }
        assert!(common::poll_times(1, socket.flush()).await.is_none());
        assert_eq!(socket.get_ref().0, b"\x81\x03one");
        socket.flush().await.unwrap();
        socket.send("two").await.unwrap();
        assert_eq!(socket.accepted(), 2);
        assert_eq!(socket.get_ref().0, b"\x81\x03one\x81\x03two");
    });
}

#[test]
fn a_flush_that_is_pending_first_keeps_its_limit_and_survives_cancellation() {
    #[derive(Default)]
    struct Slow {
        bytes: Vec<u8>,
        attempts: usize,
        ready_at: usize,
    }
    impl AsyncRead for Slow {
        async fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            std::future::pending().await
        }
    }
    impl AsyncWrite for Slow {
        async fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        async fn flush(&mut self) -> std::io::Result<()> {
            self.attempts += 1;
            if self.attempts < self.ready_at {
                std::future::pending().await
            }
            Ok(())
        }
    }
    const LIMIT: Duration = Duration::from_millis(50);
    let open = |ready_at| {
        let mut config = quiet();
        config.send_timeout = Some(LIMIT);
        let stream = Slow {
            ready_at,
            ..Slow::default()
        };
        WebSocket::new(stream, Role::Server, config, vec![]).unwrap()
    };
    run(async {
        // The look before the wait and the wait itself, then the flush after a cancellation.
        let mut socket = open(3);
        assert!(common::poll_times(1, socket.send("one")).await.is_none());
        assert_eq!(socket.get_ref().attempts, 2);
        socket.flush().await.unwrap();
        assert_eq!(socket.get_ref().attempts, 3);
        assert_eq!(socket.get_ref().bytes, b"\x81\x03one");

        let mut socket = open(usize::MAX);
        let start = Instant::now();
        assert!(matches!(socket.send("two").await, Err(Error::SendTimeout)));
        assert!(start.elapsed() >= LIMIT);
        assert_eq!(socket.get_ref().bytes, b"\x81\x03two");
    });
}

#[test]
fn cancelled_receive_keeps_pumped_bytes_and_retries_the_flush() {
    #[derive(Default)]
    struct Buffered {
        bytes: Vec<u8>,
        attempts: usize,
    }
    impl AsyncRead for Buffered {
        async fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            std::future::pending().await
        }
    }
    impl AsyncWrite for Buffered {
        async fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        async fn flush(&mut self) -> std::io::Result<()> {
            self.attempts += 1;
            if self.attempts == 1 {
                std::future::pending().await
            } else {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }
    }
    let mut socket = WebSocket::new(Buffered::default(), Role::Server, quiet(), vec![]).unwrap();
    run(async {
        socket.queue("one").unwrap();
        assert!(common::poll_times(1, socket.recv()).await.is_none());
        // A slow machine can reach the 1 ms retry within the same poll.
        assert_ne!(socket.get_ref().attempts, 0);
        for _ in 0..2 {
            assert!(
                matches!(socket.flush().await, Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::BrokenPipe)
            );
        }
        assert_eq!(socket.get_ref().attempts, 2);
        assert_eq!(socket.get_ref().bytes, b"\x81\x03one");
    });
}

#[test]
fn admission_counts_the_chunk_that_the_receiver_writes() {
    // L4. Two messages of 94 encoded bytes pass a mark of 100, not three.
    let mut config = quiet();
    config.write_buffer = 100;
    let shape = Shape {
        capacity: 1,
        ..SMALL
    };
    let (_peer, (mut rx, mut tx)) = divided(shape, config);
    run(async {
        let fill = async {
            while timeout(Duration::from_millis(5), tx.ready()).await.is_ok() {
                tx.queue(&[0; 92][..]).unwrap();
                // Let the receiver take the frames.
                sleep(Duration::from_millis(2)).await;
            }
        };
        race(fill, async {
            rx.recv().await.unwrap();
        })
        .await;
        assert_eq!(tx.accepted(), 2);
    });
}

#[test]
fn the_stream_is_closed_for_writing_before_the_end_is_reported() {
    let shape = Shape {
        stutter: true,
        ..WIDE
    };
    for polls in 1..6 {
        for split in [false, true] {
            // One end closes properly and one breaks the protocol.
            for input in [CLOSE, b"\xff"] {
                let (mut peer, mut socket) = server(shape, quiet());
                run(async {
                    feed(&mut peer, input).await;
                    // Every receive is dropped, also while it closes the stream.
                    let (result, _keep);
                    if split {
                        let mut halves = socket.into_split(End::split);
                        result = dropping!(polls, halves.0.recv());
                        _keep = (Some(halves), None);
                    } else {
                        result = dropping!(polls, socket.recv());
                        _keep = (None, Some(socket));
                    }
                    assert_eq!(result.is_ok(), input == CLOSE);
                    let mut bytes = [0; 64];
                    assert_eq!(
                        peer.read(&mut bytes).await.unwrap(),
                        2 + 2 * usize::from(input != CLOSE)
                    );
                    assert_eq!(peer.read(&mut bytes).await.unwrap(), 0);
                });
            }
        }
    }
}

#[test]
fn unusable_configurations_are_refused() {
    // L6. A zero interval would send pings without a pause.
    let base = Config::default;
    let zero = Some(Duration::ZERO);
    for (config, field) in [
        (
            {
                let mut config = base();
                config.ping_interval = zero;
                config
            },
            "ping_interval",
        ),
        (
            {
                let mut config = base();
                config.idle_timeout = zero;
                config
            },
            "idle_timeout",
        ),
        (
            {
                let mut config = base();
                config.message_timeout = zero;
                config
            },
            "message_timeout",
        ),
        (
            {
                let mut config = base();
                config.read_buffer = 0;
                config
            },
            "read_buffer",
        ),
        (
            {
                let mut config = base();
                config.write_buffer = 0;
                config
            },
            "write_buffer",
        ),
    ] {
        let result = WebSocket::new(pipe(WIDE).0, Role::Server, config, vec![]);
        assert!(matches!(result, Err(Error::Config(name)) if name == field));
    }
}

#[test]
fn a_blocked_reply_does_not_delay_input() {
    // The peer takes nothing, and sends only after each message was received.
    let (mut peer, mut socket) = server(SMALL, quiet());
    run(async {
        socket.queue(&BIG[..]).unwrap();
        for _ in 0..100 {
            let (received, ()) = join(socket.recv(), feed(&mut peer, TEXT)).await;
            assert!(is_text(received.unwrap()));
        }
    });
}

const PING: &[u8] = b"\x89\x80\0\0\0\0";
/// The header of a binary message of 1000 bytes.
const LARGE: &[u8] = b"\x82\xfe\x03\xe8\0\0\0\0";

#[test]
fn a_peer_cannot_keep_a_message_unfinished() {
    // Every byte ends the silence, but none may extend the time of the message.
    let frame = (LARGE, &b"\0"[..]);
    let fragments = (&b"\x02\x81\0\0\0\0x"[..], PING);
    for (start, more) in [frame, fragments] {
        for split in [false, true] {
            // Dropping the receive again and again must not restart the time.
            for patience in [Duration::from_secs(9), Duration::from_millis(5)] {
                let mut config = quiet();
                config.message_timeout = Some(SHORT);
                let (mut peer, mut socket) = server(WIDE, config);
                let drip = async {
                    feed(&mut peer, start).await;
                    loop {
                        sleep(Duration::from_millis(2)).await;
                        feed(&mut peer, more).await;
                    }
                };
                let receive = async {
                    let result = if split {
                        let (mut rx, _tx) = socket.into_split(End::split);
                        loop {
                            if let Ok(result) = timeout(patience, rx.recv()).await {
                                break result;
                            }
                        }
                    } else {
                        loop {
                            if let Ok(result) = timeout(patience, socket.recv()).await {
                                break result;
                            }
                        }
                    };
                    assert!(matches!(result, Err(Error::MessageTimeout)), "{result:?}");
                };
                run(async {
                    let end = timeout(Duration::from_secs(10), race(drip, receive)).await;
                    assert!(end.is_ok(), "still waiting");
                });
            }
        }
    }
}

/// An endless message of empty fragments. Input is always ready, and every read
/// takes ten milliseconds of the test clock. The stream ends after 100 reads.
struct Flood {
    clock: TestClock,
    reads: Arc<AtomicUsize>,
    sent: usize,
}
impl AsyncRead for Flood {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        if self.reads.fetch_add(1, Ordering::Relaxed) == 100 {
            return Ok(0);
        }
        self.clock.advance(Duration::from_millis(10));
        for byte in &mut *dst {
            // A text frame without payload or end, then empty continuations,
            // all with a zero masking key.
            *byte = match self.sent % 6 {
                0 => u8::from(self.sent == 0),
                1 => 0x80,
                _ => 0,
            };
            self.sent += 1;
        }
        Ok(dst.len())
    }
}
impl AsyncWrite for Flood {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        Ok(src.len())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn input_that_is_always_ready_does_not_extend_the_time_of_a_message() {
    let clock = TestClock::new();
    let reads = Arc::new(AtomicUsize::new(0));
    let stream = Flood {
        clock: clock.clone(),
        reads: reads.clone(),
        sent: 0,
    };
    let mut config = quiet();
    config.message_timeout = Some(Duration::from_millis(100));
    run(clock.scope(async {
        let mut socket = WebSocket::new(stream, Role::Server, config, vec![]).unwrap();
        let received = socket.recv().await;
        assert!(
            matches!(received, Err(Error::MessageTimeout)),
            "{received:?}"
        );
    }));
    // The first read begins the message. Ten more reach the limit, and one more
    // is the last look.
    assert!(reads.load(Ordering::Relaxed) <= 13, "{reads:?}");
}

#[test]
fn the_time_of_a_message_runs_while_the_application_pauses() {
    let mut config = quiet();
    config.message_timeout = Some(4 * SHORT);
    // The rest takes several reads.
    config.read_buffer = 100;
    let (mut peer, mut socket) = server(WIDE, config);
    run(async {
        feed(&mut peer, LARGE).await;
        assert!(timeout(Duration::from_millis(5), socket.recv())
            .await
            .is_err());
        feed(&mut peer, &BIG).await;
        sleep(5 * SHORT).await;
        let received = socket.recv().await;
        let ended = matches!(received, Err(Error::MessageTimeout));
        assert!(ended, "{received:?}");
    });
}

#[test]
fn each_message_has_its_own_time() {
    // Every read ends inside a frame, so input never pauses between messages.
    let unit = [TEXT, PING].concat();
    for cut in [3, TEXT.len() + 3] {
        let mut config = quiet();
        config.message_timeout = Some(4 * SHORT);
        let (mut peer, mut socket) = server(WIDE, config);
        run(async {
            feed(&mut peer, &unit[..cut]).await;
            let next = [&unit[cut..], &unit[..cut]].concat();
            let send = async {
                for _ in 0..60 {
                    sleep(Duration::from_millis(5)).await;
                    feed(&mut peer, &next).await;
                }
            };
            let receive = async {
                for _ in 0..60 {
                    assert!(is_text(socket.recv().await.unwrap()));
                }
            };
            join(send, receive).await;
        });
    }
}

#[test]
fn input_does_not_extend_the_time_of_a_blocked_write() {
    enum Call {
        Flush,
        Send,
        Receive,
    }
    // The peer reads nothing. It sends with short pauses or without any.
    for pause in [Some(Duration::from_millis(5)), None] {
        for call in [Call::Flush, Call::Send, Call::Receive] {
            for split in [false, true] {
                let mut config = quiet();
                config.send_timeout = Some(4 * SHORT);
                let (mut peer, mut socket) = server(SMALL, config);
                let input = async {
                    loop {
                        feed(&mut peer, PING).await;
                        match pause {
                            Some(pause) => sleep(pause).await,
                            None => ritsu::coop::yield_now().await,
                        }
                    }
                };
                let output = async {
                    let result = if split {
                        let (mut rx, mut tx) = socket.into_split(End::split);
                        let send = async {
                            match call {
                                Call::Flush => {
                                    tx.queue(&BIG[..]).unwrap();
                                    tx.flush().await
                                }
                                Call::Send => tx.send(&BIG[..]).await,
                                Call::Receive => {
                                    tx.queue(&BIG[..]).unwrap();
                                    sleep(10 * SHORT).await;
                                    tx.ready().await
                                }
                            }
                        };
                        let result = std::cell::RefCell::new(Ok(()));
                        let send = async { *result.borrow_mut() = send.await };
                        let receive = async { drop(rx.recv().await) };
                        race(receive, send).await;
                        result.into_inner()
                    } else {
                        match call {
                            Call::Flush => {
                                socket.queue(&BIG[..]).unwrap();
                                socket.flush().await
                            }
                            Call::Send => socket.send(&BIG[..]).await,
                            Call::Receive => {
                                socket.queue(&BIG[..]).unwrap();
                                assert!(timeout(10 * SHORT, socket.recv()).await.is_err());
                                socket.queue("more")
                            }
                        }
                    };
                    assert!(matches!(result, Err(Error::SendTimeout)), "{result:?}");
                };
                run(async {
                    let end = timeout(Duration::from_secs(5), race(input, output)).await;
                    assert!(end.is_ok(), "still waiting");
                });
            }
        }
    }
}

#[test]
fn a_blocked_send_does_not_keep_a_message_unfinished() {
    for (patience, queued) in [
        (Duration::from_secs(9), false),
        (Duration::from_millis(5), false),
        (Duration::from_millis(5), true),
    ] {
        let mut config = quiet();
        config.message_timeout = Some(SHORT);
        let (peer, mut socket) = server(SMALL, config);
        let End { reader, mut writer } = peer;
        run(async {
            socket.queue(&BIG[..]).unwrap();
            let drip = async {
                if queued {
                    Transfer::new(TEXT).write_all(&mut writer).await.unwrap();
                }
                Transfer::new(LARGE).write_all(&mut writer).await.unwrap();
                loop {
                    sleep(Duration::from_millis(10)).await;
                    let mut more = Transfer::new(&b"\0"[..]);
                    more.write_all(&mut writer).await.unwrap();
                }
            };
            let send = async {
                let sent = loop {
                    // A dropped flush counts as well.
                    if let Ok(result) = timeout(patience, socket.flush()).await {
                        break result;
                    }
                };
                assert!(matches!(sent, Err(Error::Closed)), "{sent:?}");
                if queued {
                    assert!(is_text(socket.recv().await.unwrap()));
                }
                let received = socket.recv().await;
                let ended = matches!(received, Err(Error::MessageTimeout));
                assert!(ended, "{received:?}");
            };
            let end = timeout(Duration::from_secs(5), race(drip, send)).await;
            assert!(end.is_ok(), "still waiting");
        });
        drop(reader);
    }
}

#[test]
fn the_time_of_a_message_runs_during_a_send_that_does_not_read() {
    let mut config = quiet();
    config.message_timeout = Some(4 * SHORT);
    config.read_ahead = 0;
    config.read_buffer = 100;
    let (mut peer, mut socket) = server(SMALL, config);
    run(async {
        feed(&mut peer, LARGE).await;
        let first = timeout(Duration::from_millis(5), socket.recv()).await;
        assert!(first.is_err());
        socket.queue(&BIG[..]).unwrap();
        assert!(timeout(5 * SHORT, socket.flush()).await.is_err());
        let receive = async {
            let received = socket.recv().await;
            let ended = matches!(received, Err(Error::MessageTimeout));
            assert!(ended, "{received:?}");
        };
        race(feed(&mut peer, &BIG), async {
            receive.await;
        })
        .await;
    });
}

/// Interrupts this many of the next operations, even if they could proceed.
#[derive(Clone, Default)]
struct Signals(Arc<AtomicUsize>);
impl Signals {
    fn send(&self, count: usize) {
        self.0.store(count, Ordering::Relaxed);
    }
    fn interrupt(&self) -> io::Result<()> {
        let left = self.0.load(Ordering::Relaxed);
        if left == 0 {
            return Ok(());
        }
        self.send(left - 1);
        Err(io::ErrorKind::Interrupted.into())
    }
}
struct Interrupted<S>(S, Signals);
impl<S: AsyncRead> AsyncRead for Interrupted<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.1.interrupt()?;
        self.0.read(dst).await
    }
}
impl<S: AsyncWrite> AsyncWrite for Interrupted<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.1.interrupt()?;
        self.0.write(src).await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.0.close_write().await
    }
}
fn interrupted(config: Config) -> (End, WebSocket<Interrupted<End>>, Signals) {
    let (peer, end) = pipe(WIDE);
    let signals = Signals::default();
    let end = Interrupted(end, signals.clone());
    let socket = WebSocket::new(end, Role::Server, config, vec![]).unwrap();
    (peer, socket, signals)
}
fn halves(end: Interrupted<End>) -> (Interrupted<ReadEnd>, Interrupted<WriteEnd>) {
    let (reader, writer) = end.0.split();
    (
        Interrupted(reader, end.1.clone()),
        Interrupted(writer, end.1),
    )
}

#[test]
fn an_interrupted_look_after_a_limit_does_not_prove_silence() {
    #[derive(Debug, Clone, Copy)]
    enum Limit {
        Idle,
        Message,
        Close,
    }
    // Start the receive, stay away past the limit and come back.
    async fn late<T>(
        receive: impl Future<Output = T>,
        limit: Limit,
        peer: &mut End,
        signals: &Signals,
        count: usize,
    ) -> T {
        let mut receive = pin!(receive);
        if let Limit::Message = limit {
            feed(peer, LARGE).await;
            let waits = poll_fn(|cx| Poll::Ready(receive.as_mut().poll(cx).is_pending()));
            assert!(waits.await);
            feed(peer, &BIG).await;
        }
        sleep(Duration::from_millis(15)).await;
        signals.send(count);
        receive.await
    }
    for limit in [Limit::Idle, Limit::Message, Limit::Close] {
        for split in [false, true] {
            for count in [0, 1, 2, 3, 50] {
                let mut config = quiet();
                let short = Duration::from_millis(5);
                match limit {
                    Limit::Idle => config.idle_timeout = Some(short),
                    Limit::Message => config.message_timeout = Some(short),
                    Limit::Close => config.close_timeout = short,
                }
                let (mut peer, mut socket, signals) = interrupted(config);
                run(async {
                    match limit {
                        Limit::Idle => feed(&mut peer, TEXT).await,
                        Limit::Message => {}
                        Limit::Close => {
                            feed(&mut peer, TEXT).await;
                            socket.start_close(None);
                        }
                    }
                    let received = if split {
                        let (mut rx, _tx) = socket.into_split(halves);
                        late(rx.recv(), limit, &mut peer, &signals, count).await
                    } else {
                        late(socket.recv(), limit, &mut peer, &signals, count).await
                    };
                    let context = format!("{limit:?} {split} {count} {received:?}");
                    let expected = match limit {
                        Limit::Message => Message::Binary(BIG.to_vec()),
                        _ => Message::Text("hi".into()),
                    };
                    assert_eq!(received.ok().flatten(), Some(expected), "{context}");
                });
            }
        }
    }
}

#[test]
fn an_interrupted_write_after_a_limit_does_not_prove_a_blocked_peer() {
    for split in [false, true] {
        for count in [0, 1, 2, 3, 50] {
            let mut config = quiet();
            config.close_timeout = Duration::from_millis(5);
            let (mut peer, mut socket, signals) = interrupted(config);
            run(async {
                socket.start_close(None);
                sleep(Duration::from_millis(15)).await;
                signals.send(count);
                let _keep = if split {
                    let (rx, mut tx) = socket.into_split(halves);
                    tx.flush().await.unwrap();
                    (Some((rx, tx)), None)
                } else {
                    socket.flush().await.unwrap();
                    (None, Some(socket))
                };
                let mut bytes = [0; 2];
                let arrived = timeout(Duration::from_secs(1), peer.read(&mut bytes)).await;
                assert!(matches!(arrived, Ok(Ok(2))), "{split} {count}");
                assert_eq!(&bytes, b"\x88\x00");
            });
        }
    }
}

#[test]
fn endless_interruptions_do_not_extend_a_limit_for_long() {
    for split in [false, true] {
        let mut config = quiet();
        config.idle_timeout = Some(Duration::from_millis(5));
        let (_peer, mut socket, signals) = interrupted(config);
        signals.send(usize::MAX);
        run(async {
            let end = timeout(Duration::from_secs(5), async {
                if split {
                    socket.into_split(halves).0.recv().await
                } else {
                    socket.recv().await
                }
            });
            assert!(matches!(end.await, Ok(Err(Error::IdleTimeout))));
        });
    }
}

/// Input is always ready and output never.
struct Ready {
    input: Vec<u8>,
    taken: Arc<AtomicUsize>,
}

impl AsyncRead for Ready {
    async fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let rest = &self.input[self.taken.load(Ordering::Relaxed)..];
        if rest.is_empty() {
            std::future::pending::<()>().await;
        }
        let count = rest.len().min(bytes.len());
        bytes[..count].copy_from_slice(&rest[..count]);
        self.taken.fetch_add(count, Ordering::Relaxed);
        Ok(count)
    }
}

impl AsyncWrite for Ready {
    async fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        std::future::pending().await
    }
    async fn flush(&mut self) -> io::Result<()> {
        std::future::pending().await
    }
}

#[test]
fn a_turn_takes_less_input_with_many_frames_than_with_much_payload() {
    let read = Config::default().read_buffer;
    let empty = b"\0\x80\0\0\0\0";
    let begin = b"\x02\x80\0\0\0\0";
    let end = b"\x80\x80\0\0\0\0";
    let large = [&b"\x82\xff\0\0\0\0\0\x08\0\0\0\0\0\0"[..], &[7; 32 * 16384]].concat();
    let message = [&begin[..], &empty.repeat(2 * read / empty.len()), end].concat();
    for (input, small) in [
        ([&begin[..], &empty.repeat(80_000)].concat(), true),
        // The messages do not end the turn either.
        (message.repeat(16), true),
        (large, false),
    ] {
        // A blocked send reads as well, but one slice of time also ends its turn.
        for sends in [false, true] {
            let taken = Arc::new(AtomicUsize::new(0));
            let stream = Ready {
                input: input.clone(),
                taken: taken.clone(),
            };
            let mut socket = WebSocket::new(stream, Role::Server, quiet(), vec![]).unwrap();
            let mut most = 0;
            run(async {
                let mut work = pin!(async {
                    if sends {
                        socket.send("x").await.unwrap();
                    }
                    while socket.recv().await.unwrap().is_some() {}
                });
                let mut last = 0;
                poll_fn(|cx| {
                    assert!(work.as_mut().poll(cx).is_pending());
                    let now = taken.load(Ordering::Relaxed);
                    most = most.max(now - last);
                    last = now;
                    if now == input.len() || (sends && most > 0) {
                        return Poll::Ready(());
                    }
                    Poll::Pending
                })
                .await;
            });
            if small {
                assert!(most <= 2 * read, "{most} {sends}");
            } else if !sends {
                assert!(most >= 16 * read, "{most}");
            }
        }
    }
}

/// Accepts no byte before `opens`. Then every write and flush succeeds. A ping
/// arrives every millisecond, more often than a blocked send looks at its output.
struct Pinging {
    opens: Instant,
    next: Instant,
}
impl AsyncRead for Pinging {
    async fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        // The peer sends on its own clock, so a dropped read does not delay it.
        sleep(self.next.saturating_duration_since(Instant::now())).await;
        self.next = Instant::now() + Duration::from_millis(1);
        let ping = b"\x89\x80\0\0\0\0";
        bytes[..ping.len()].copy_from_slice(ping);
        Ok(ping.len())
    }
}
impl AsyncWrite for Pinging {
    async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        sleep(self.opens.saturating_duration_since(Instant::now())).await;
        Ok(bytes.len())
    }
}

#[test]
fn pings_do_not_keep_a_send_that_was_blocked_from_returning() {
    let stream = Pinging {
        opens: Instant::now() + Duration::from_millis(40),
        next: Instant::now(),
    };
    let mut socket = WebSocket::new(stream, Role::Server, quiet(), vec![]).unwrap();
    run(async {
        let sent = timeout(Duration::from_secs(5), socket.send("answer")).await;
        assert!(matches!(sent, Ok(Ok(()))), "{sent:?}");
    });
}

/// Every flush takes one more turn, and the peer answers it with a ping.
#[derive(Clone, Default)]
struct Echo(Arc<AtomicUsize>);
impl AsyncRead for Echo {
    async fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        // The flush wakes the task, which is also the one that reads.
        poll_fn(|_| match self.0.load(Ordering::Relaxed) {
            0 => Poll::Pending,
            _ => Poll::Ready(()),
        })
        .await;
        self.0.fetch_sub(1, Ordering::Relaxed);
        let ping = b"\x89\x80\0\0\0\0";
        bytes[..ping.len()].copy_from_slice(ping);
        Ok(ping.len())
    }
}
impl AsyncWrite for Echo {
    async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Ok(bytes.len())
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.0.fetch_add(1, Ordering::Relaxed);
        let mut yielded = false;
        poll_fn(|cx| {
            if std::mem::replace(&mut yielded, true) {
                return Poll::Ready(Ok(()));
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        })
        .await
    }
}

#[test]
fn pings_that_the_receiver_answers_do_not_keep_a_sender_from_returning() {
    let socket = WebSocket::new(Echo::default(), Role::Server, quiet(), vec![]).unwrap();
    let (mut rx, mut tx) = socket.into_split(|stream| (stream.clone(), stream));
    run(async {
        let send = async { Some(timeout(Duration::from_secs(5), tx.send("answer")).await) };
        let receive = async {
            let received = rx.recv().await;
            panic!("pings are no message: {received:?}");
        };
        let sent = race(send, receive).await;
        assert!(matches!(sent, Some(Ok(Ok(())))), "{sent:?}");
    });
}
