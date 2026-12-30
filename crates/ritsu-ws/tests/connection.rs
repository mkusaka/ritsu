mod common;
use common::{pipe, run, End, Rng, Shape, TINY, WIDE};
use ritsu::{
    future::{join, race},
    io::{AsyncRead, AsyncWrite, Transfer},
    time::{sleep, timeout},
};
use ritsu_ws::{
    accept, connect,
    frame::{Decoder, Encoder, Event, Limits, Opcode, ProtocolError, Role},
    handshake::{ClientRequest, HandshakeError, HeadError, Rejection, ServerOptions},
    CloseCode, CloseFrame, Config, Error, Message, ReuniteError, WebSocket,
};
use std::{num::NonZeroUsize, time::Duration};

const LONG: Duration = Duration::from_secs(50);

fn sockets(shape: Shape, config: &Config) -> (WebSocket<End>, WebSocket<End>) {
    let (a, b) = pipe(shape);
    (
        WebSocket::new(a, Role::Client, config.clone(), vec![]).unwrap(),
        WebSocket::new(b, Role::Server, config.clone(), vec![]).unwrap(),
    )
}

fn text(value: &str) -> Message {
    Message::Text(value.into())
}
fn status(code: CloseCode, reason: &str) -> CloseFrame {
    CloseFrame::new(code, reason).unwrap()
}

/// A peer that works with frames directly.
struct Peer<S> {
    stream: S,
    encoder: Encoder,
    decoder: Decoder,
}
impl<S: AsyncRead + AsyncWrite> Peer<S> {
    fn new(stream: S, role: Role) -> Self {
        Self {
            stream,
            encoder: Encoder::new(role),
            decoder: Decoder::new(role, Limits::default()),
        }
    }
    fn frame(&mut self, fin: bool, opcode: Opcode, payload: &[u8], out: &mut Vec<u8>) {
        // Every peer in these tests is a client.
        let key = Some([1, 2, 3, 4]);
        self.encoder.encode(fin, opcode, payload, key, out).unwrap();
    }
    async fn send(&mut self, opcode: Opcode, payload: &[u8]) {
        let mut out = Vec::new();
        self.frame(true, opcode, payload, &mut out);
        self.raw(&out).await;
    }
    async fn raw(&mut self, bytes: &[u8]) {
        Transfer::new(bytes)
            .write_all(&mut self.stream)
            .await
            .unwrap();
    }
    /// Panics if the connection under test sends a malformed frame.
    async fn next(&mut self) -> Option<Event> {
        loop {
            let mut byte = [0];
            if self.stream.read(&mut byte).await.unwrap() == 0 {
                assert!(self.decoder.is_idle(), "torn frame");
                return None;
            }
            if let (_, Some(event)) = self.decoder.decode(&mut byte).unwrap() {
                return Some(event);
            }
        }
    }
}

fn raw_peer(shape: Shape, config: &Config) -> (Peer<End>, WebSocket<End>) {
    let (a, b) = pipe(shape);
    (
        Peer::new(a, Role::Client),
        WebSocket::new(b, Role::Server, config.clone(), vec![]).unwrap(),
    )
}

#[test]
fn maximum_write_buffer_can_load_a_chunk() {
    let mut config = Config::default();
    config.write_buffer = usize::MAX;
    let (mut client, mut server) = sockets(WIDE, &config);
    run(async {
        client.send("x").await.unwrap();
        assert_eq!(server.recv().await.unwrap(), Some(text("x")));
    });
}

#[test]
fn messages_and_close_over_one_byte_streams() {
    for fragment in [None, NonZeroUsize::new(1), NonZeroUsize::new(3)] {
        let mut config = Config::default();
        config.fragment_size = fragment;
        let (mut client, mut server) = sockets(TINY, &config);
        run(async {
            let echo = async {
                while let Some(message) = server.recv().await.unwrap() {
                    server.send(&message).await.unwrap();
                }
                server
            };
            let talk = async {
                for message in [
                    text(""),
                    text("a\u{20ac}\u{1f600}"),
                    Message::Binary(vec![9; 300]),
                    Message::Binary(vec![]),
                ] {
                    client.send(&message).await.unwrap();
                    assert_eq!(client.recv().await.unwrap(), Some(message));
                }
                client
                    .close(status(CloseCode::GOING_AWAY, "done"))
                    .await
                    .unwrap();
                assert_eq!(client.recv().await.unwrap(), None);
                assert!(matches!(client.send("late").await, Err(Error::Closed)));
                assert_eq!(client.accepted(), 4);
                client
            };
            let (mut server, client) = join(echo, talk).await;
            let seen = server.peer_close().cloned();
            assert_eq!(seen, Some(status(CloseCode::GOING_AWAY, "done")));
            assert_eq!(client.peer_close(), Some(&CloseCode::GOING_AWAY.into()));
            assert!(matches!(server.send("late").await, Err(Error::Closed)));
        });
    }
}

/// Everything the server does here is dropped after a few polls. The peer sees
/// each frame exactly once, intact and in order.
#[test]
fn dropped_operations_neither_lose_nor_repeat_nor_tear_frames() {
    for polls in 1..12 {
        let mut config = Config::default();
        config.fragment_size = NonZeroUsize::new(4);
        config.write_buffer = 8;
        let (mut peer, mut server) = raw_peer(TINY, &config);
        let messages = ["first", "", "\u{1f600} second", "third message"].map(text);
        run(async {
            let serve = async {
                let mut received = Vec::new();
                while let Some(message) = dropping!(polls, server.recv()).unwrap() {
                    // Alternate the explicit steps with the combined call.
                    let before = server.accepted();
                    if received.len() % 2 == 0 {
                        dropping!(polls, server.ready()).unwrap();
                        server.queue(&message).unwrap();
                        dropping!(polls, server.flush()).unwrap();
                    } else {
                        loop {
                            let sent = common::poll_times(polls, server.send(&message)).await;
                            if server.accepted() > before {
                                break;
                            }
                            assert!(sent.is_none());
                            ritsu::coop::yield_now().await;
                        }
                        // The rest goes out with the next operation.
                    }
                    assert_eq!(server.accepted(), before + 1);
                    received.push(message);
                }
                drop(server);
                received
            };
            let talk = async {
                let mut out = Vec::new();
                for (index, message) in messages.iter().enumerate() {
                    let Message::Text(text) = message else {
                        unreachable!()
                    };
                    let (head, tail) = text.as_bytes().split_at(text.len() / 2);
                    peer.frame(false, Opcode::Text, head, &mut out);
                    peer.frame(true, Opcode::Ping, &[index as u8], &mut out);
                    peer.frame(true, Opcode::Continuation, tail, &mut out);
                }
                peer.frame(true, Opcode::Close, b"\x03\xe8", &mut out);
                let Peer {
                    mut stream,
                    encoder,
                    decoder,
                } = peer;
                // Send and receive at once, like a peer with split halves.
                let placeholder = pipe(TINY).0;
                let End { reader, mut writer } = std::mem::replace(&mut stream, placeholder);
                let mut peer = Peer {
                    stream: Joined(reader),
                    encoder,
                    decoder,
                };
                let write = async {
                    Transfer::new(&out[..])
                        .write_all(&mut writer)
                        .await
                        .unwrap();
                    writer
                };
                let read = async {
                    let mut events = Vec::new();
                    while let Some(event) = peer.next().await {
                        events.push(event);
                    }
                    events
                };
                join(write, read).await.1
            };
            let (received, events) = join(serve, talk).await;
            assert_eq!(received, messages);
            let echoed: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    Event::Message(message) => Some(message.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(echoed, messages, "after {polls} polls");
            // Later pings may replace unanswered ones, never reorder them.
            let pongs: Vec<u8> = events
                .iter()
                .filter_map(|event| match event {
                    Event::Pong(payload) => Some(payload[0]),
                    _ => None,
                })
                .collect();
            assert!(pongs.is_sorted_by(|a, b| a < b), "{pongs:?}");
            let close = Event::Close(Some(CloseCode::NORMAL.into()));
            assert_eq!(events.last(), Some(&close));
        });
    }
}

/// Reads from one half only.
struct Joined(common::ReadEnd);
impl AsyncRead for Joined {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> std::io::Result<usize> {
        self.0.read(dst).await
    }
}
impl AsyncWrite for Joined {
    async fn write<'a>(&'a mut self, _: &'a [u8]) -> std::io::Result<usize> {
        unreachable!()
    }
}

#[test]
fn random_cancellation_with_both_forms() {
    for seed in 0..60 {
        let mut rng = Rng::new(seed);
        let shape = Shape {
            capacity: 1 + rng.below(40),
            step: 1 + rng.below(20),
            stutter: rng.chance(2),
        };
        let mut config = Config::default();
        config.fragment_size = NonZeroUsize::new(rng.below(30));
        config.read_buffer = 1 + rng.below(50);
        config.write_buffer = 1 + rng.below(200);
        config.ping_interval = rng.chance(2).then_some(Duration::from_millis(1));
        config.server_close_timeout = Duration::ZERO;
        let (client, server) = sockets(shape, &config);
        let messages = |rng: &mut Rng| -> Vec<Message> {
            (0..12)
                .map(|_| {
                    let size = rng.below(120);
                    if rng.chance(2) {
                        Message::Text(rng.text(size))
                    } else {
                        Message::Binary(rng.bytes(size))
                    }
                })
                .collect()
        };
        let (up, down) = (messages(&mut rng), messages(&mut rng));
        let seeds = [(); 4].map(|_| rng.next());
        run(async {
            let (client_rx, client_tx) = client.into_split(End::split);
            let (server_rx, server_tx) = server.into_split(End::split);
            let send = |mut tx: ritsu_ws::Sender<common::WriteEnd>, list: Vec<Message>, seed| async move {
                let mut rng = Rng::new(seed);
                for message in &list {
                    dropping!(1 + rng.below(9), tx.ready()).unwrap();
                    tx.queue(message).unwrap();
                    if rng.chance(2) {
                        dropping!(1 + rng.below(9), tx.flush()).unwrap();
                    } else {
                        let polls = rng.below(5);
                        let _ = common::poll_times(polls, tx.flush()).await;
                    }
                }
                tx
            };
            let receive = |mut rx: ritsu_ws::Receiver<common::ReadEnd, common::WriteEnd>, seed| async move {
                let mut rng = Rng::new(seed);
                let mut list = Vec::new();
                while let Some(message) = dropping!(1 + rng.below(9), rx.recv()).unwrap() {
                    list.push(message);
                }
                (list, rx)
            };
            let sending = async {
                let (mut a, mut b) = join(
                    Box::pin(send(client_tx, up.clone(), seeds[0])),
                    Box::pin(send(server_tx, down.clone(), seeds[1])),
                )
                .await;
                // Dropped before they are written. The receivers complete them.
                let _ = common::poll_times(1, a.close(None)).await;
                let _ = common::poll_times(1, b.close(None)).await;
            };
            let receiving = join(
                Box::pin(receive(server_rx, seeds[2])),
                Box::pin(receive(client_rx, seeds[3])),
            );
            let (_, ((at_server, _a), (at_client, _b))) = join(sending, receiving).await;
            assert!(at_server == up && at_client == down, "seed {seed}");
        });
    }
}

#[test]
fn a_divided_connection_can_be_reunited() {
    let (client, server) = sockets(NARROW, &Config::default());
    let (peer, _other) = sockets(NARROW, &Config::default());
    run(async {
        let mut client = client.with_protocol(Some("chat".into()));
        let stream = std::ptr::from_ref(client.get_ref());
        assert_eq!(stream, std::ptr::from_mut(client.get_mut()).cast_const());
        assert_eq!(client.protocol(), Some("chat"));
        let (receiver, mut sender) = client.into_split(End::split);
        assert_eq!(receiver.protocol(), Some("chat"));
        // A part of a frame has been written, and a message is queued.
        let message = Message::Binary(vec![7; 200]);
        assert!(common::poll_times(2, sender.send(&message)).await.is_none());
        sender.queue("second").unwrap();
        // The other connection stays usable after a mistake.
        let (other_receiver, other_sender) = server.into_split(End::split);
        let error = receiver.reunite(other_sender, |r, w| (r, w)).unwrap_err();
        let ReuniteError(receiver, other_sender) = error;
        let end = |reader, writer| End { reader, writer };
        let mut server = other_receiver.reunite(other_sender, end).unwrap();
        let mut client = receiver.reunite(sender, end).unwrap();
        assert_eq!(client.protocol(), Some("chat"));
        assert_eq!(client.accepted(), 2);
        let receive = async {
            assert_eq!(server.recv().await.unwrap(), Some(message.clone()));
            assert_eq!(server.recv().await.unwrap(), Some(text("second")));
            assert_eq!(server.recv().await.unwrap(), None);
        };
        let (closed, ()) = join(client.close(CloseCode::NORMAL), receive).await;
        closed.unwrap();
        // The halves can also be taken apart.
        let (receiver, sender) = peer.into_split(End::split);
        let halves = receiver.reunite(sender, |r, w| (r, w)).unwrap();
        let (_reader, mut writer) = halves.into_inner();
        writer.write(b"x").await.unwrap();
    });
}

#[test]
fn chat_disconnects_only_the_stalled_reader() {
    // One writer per peer. A timeout drops that socket, never replays a frame.
    async fn deliver(mut peer: WebSocket<End>, line: &str) -> Option<WebSocket<End>> {
        assert!(line.len() <= 128);
        timeout(Duration::from_millis(100), peer.send(line))
            .await
            .ok()?
            .unwrap();
        Some(peer)
    }

    run(async {
        let mut config = Config::default();
        config.limits.max_message = 128;
        config.limits.max_frame = 128;
        // One byte cannot hold even the frame header. No kernel buffer guesses.
        let (mut stalled, slow) = sockets(TINY, &config);
        let (mut reader, fast) = sockets(WIDE, &config);
        let (slow, fast) = join(deliver(slow, "hello"), async {
            let fast = deliver(fast, "hello").await.unwrap();
            assert_eq!(reader.recv().await.unwrap(), Some(text("hello")));
            fast
        })
        .await;
        assert!(slow.is_none());
        assert!(matches!(stalled.recv().await, Err(Error::Eof)));
        let _fast = deliver(fast, "still here").await.unwrap();
        assert_eq!(reader.recv().await.unwrap(), Some(text("still here")));
    });
}

#[test]
fn split_sides_exchange_large_messages_at_the_same_time() {
    let shape = Shape {
        capacity: 64,
        step: 64,
        stutter: false,
    };
    let (client, server) = sockets(shape, &Config::default());
    let big = Message::Binary((0..200_000).map(|i| i as u8).collect());
    run(async {
        let side = |socket: WebSocket<End>| async {
            let (mut rx, mut tx) = socket.into_split(End::split);
            let send = async {
                tx.send(&big).await.unwrap();
                tx.close(CloseCode::NORMAL).await.unwrap();
            };
            let receive = async {
                assert_eq!(rx.recv().await.unwrap().as_ref(), Some(&big));
                assert_eq!(rx.recv().await.unwrap(), None);
            };
            join(send, receive).await;
            // Keep the stream open until both sides are done.
            (rx, tx)
        };
        join(Box::pin(side(client)), Box::pin(side(server))).await;
    });
}

#[test]
fn receiver_answers_pings_and_finishes_cancelled_sends_alone() {
    let (mut peer, server) = raw_peer(TINY, &Config::default());
    run(async {
        let (mut rx, mut tx) = server.into_split(End::split);
        // Enough polls for a part of the frame.
        assert!(common::poll_times(5, tx.send("left behind"))
            .await
            .is_none());
        assert_eq!(tx.accepted(), 1);
        drop(tx);
        let talk = async {
            assert_eq!(peer.next().await, Some(Event::Message(text("left behind"))));
            peer.send(Opcode::Ping, b"x").await;
            assert_eq!(peer.next().await, Some(Event::Pong(b"x".into())));
            peer.send(Opcode::Close, b"").await;
            assert_eq!(peer.next().await, Some(Event::Close(None)));
        };
        let (last, ()) = join(rx.recv(), talk).await;
        assert_eq!((last.unwrap(), rx.peer_close()), (None, None));
    });
}

#[test]
fn a_waiting_receiver_takes_over_a_cancelled_send() {
    let (mut peer, server) = raw_peer(TINY, &Config::default());
    run(async {
        let (mut rx, mut tx) = server.into_split(End::split);
        let cancel = async {
            // The receive is already waiting and finds the writer in use.
            ritsu::coop::yield_now().await;
            assert!(common::poll_times(9, tx.send("left behind"))
                .await
                .is_none());
            assert_eq!(peer.next().await, Some(Event::Message(text("left behind"))));
            peer.send(Opcode::Close, b"").await;
            assert_eq!(peer.next().await, Some(Event::Close(None)));
        };
        let (last, ()) = join(rx.recv(), cancel).await;
        assert_eq!(last.unwrap(), None);
    });
}

#[test]
fn blocked_output_does_not_stop_input() {
    let shape = Shape {
        capacity: 16,
        step: 16,
        stutter: false,
    };
    let (mut peer, mut server) = raw_peer(shape, &Config::default());
    let big = Message::Binary(vec![5; 5_000]);
    run(async {
        // The peer does not read, so this cannot finish.
        let blocked = timeout(Duration::from_millis(5), server.send(&big)).await;
        assert!(blocked.is_err() && server.accepted() == 1);
        for index in 0..20 {
            let (received, ()) = join(server.recv(), async {
                peer.send(Opcode::Ping, &[index]).await;
                peer.send(Opcode::Text, b"input").await;
            })
            .await;
            assert_eq!(received.unwrap(), Some(text("input")));
        }
        let drain = async {
            assert_eq!(peer.next().await, Some(Event::Message(big.clone())));
            // Twenty pings left the latest sixteen answers.
            for index in 4..20 {
                assert_eq!(peer.next().await, Some(Event::Pong(vec![index])));
            }
        };
        race(drain, async {
            server.recv().await.unwrap();
        })
        .await;
    });
}

#[test]
fn many_empty_frames_do_not_nest() {
    let (mut peer, mut server) = raw_peer(WIDE, &Config::default());
    let mut out = Vec::new();
    peer.frame(false, Opcode::Text, b"", &mut out);
    for _ in 0..50_000 {
        peer.frame(false, Opcode::Continuation, b"", &mut out);
        peer.frame(true, Opcode::Pong, b"", &mut out);
    }
    peer.frame(true, Opcode::Continuation, b"end", &mut out);
    run(async {
        peer.raw(&out).await;
        assert_eq!(server.recv().await.unwrap(), Some(text("end")));
    });
}

const NARROW: Shape = Shape {
    capacity: 64,
    step: 64,
    stutter: false,
};

#[test]
fn undivided_peers_can_send_large_messages_at_the_same_time() {
    let big = |byte| Message::Binary(vec![byte; 200_000]);
    for polls in [usize::MAX, 2] {
        let (mut client, mut server) = sockets(NARROW, &Config::default());
        run(async {
            client.queue(&big(1)).unwrap();
            server.queue(&big(2)).unwrap();
            let first = async {
                dropping!(polls, client.flush()).unwrap();
                assert!(client.recv().await.unwrap() == Some(big(2)));
            };
            let second = async {
                dropping!(polls, server.flush()).unwrap();
                // Stored messages survive a division.
                let (mut rx, tx) = server.into_split(End::split);
                assert!(rx.recv().await.unwrap() == Some(big(1)));
                (rx, tx)
            };
            join(first, second).await;
        });
    }
}

#[test]
fn a_blocked_send_stores_a_bounded_number_of_messages() {
    let mut config = Config::default();
    config.read_ahead = 1_000;
    config.send_timeout = Some(Duration::from_millis(200));
    let (peer, mut server) = raw_peer(NARROW, &config);
    let End {
        reader: _reader,
        mut writer,
    } = peer.stream;
    let mut encoder = peer.encoder;
    let written = std::cell::Cell::new(0);
    run(async {
        let flood = async {
            for index in 0..100_u8 {
                let mut frame = Vec::new();
                encoder
                    .encode(true, Opcode::Binary, &[index; 94], Some([0; 4]), &mut frame)
                    .unwrap();
                Transfer::new(&frame[..])
                    .write_all(&mut writer)
                    .await
                    .unwrap();
                written.set(index + 1);
            }
        };
        let serve = async {
            // Nobody reads this, so the limit is certain to be reached.
            let sent = server.send(&[0; 1_000][..]).await;
            assert!(matches!(sent, Err(Error::SendTimeout)));
            // At most 1000 / 94 messages are stored, and one is under way.
            assert!((1..=12).contains(&written.get()), "{}", written.get());
            for index in 0..100 {
                let expected = Message::Binary(vec![index; 94]);
                assert_eq!(server.recv().await.unwrap(), Some(expected));
            }
        };
        join(flood, serve).await;
    });
}

#[test]
fn a_blocked_send_defers_the_end_of_input() {
    // A close, a violation and EOF, each after a message.
    let endings: [&[u8]; 3] = [b"\x88\x80\0\0\0\0", b"\xff", b""];
    for (index, ending) in endings.into_iter().enumerate() {
        let mut config = Config::default();
        config.send_timeout = Some(Duration::from_millis(100));
        let (a, b) = pipe(NARROW);
        let mut server = WebSocket::new(b, Role::Server, config, vec![]).unwrap();
        let End {
            reader: _reader,
            mut writer,
        } = a;
        run(async {
            let input = [&b"\x81\x81\0\0\0\0m"[..], ending].concat();
            Transfer::new(&input[..])
                .write_all(&mut writer)
                .await
                .unwrap();
            drop(writer);
            let sent = server.send(&[0; 1_000][..]).await;
            assert!(matches!(sent, Err(Error::SendTimeout)));
            assert_eq!(server.recv().await.unwrap(), Some(text("m")));
            let last = server.recv().await;
            match index {
                0 => assert_eq!(last.unwrap(), None),
                1 => assert!(matches!(last, Err(Error::Protocol(_)))),
                _ => assert!(matches!(last, Err(Error::Eof))),
            }
        });
    }
}

#[test]
fn admission_is_bounded_while_the_peer_does_not_read() {
    let shape = Shape {
        capacity: 1,
        ..WIDE
    };
    let mut config = Config::default();
    config.write_buffer = 100;
    let (_peer, mut server) = raw_peer(shape, &config);
    run(async {
        let mut accepted = 0;
        while timeout(Duration::from_millis(5), server.ready())
            .await
            .is_ok()
        {
            server.queue(&[0; 30][..]).unwrap();
            accepted += 1;
        }
        // Frames of 32 bytes: 128 pass the mark. One byte is in flight.
        assert_eq!((accepted, server.accepted()), (4, 4));
        assert!(timeout(Duration::from_millis(5), server.send("x"))
            .await
            .is_err());
        assert_eq!(server.accepted(), 4);
    });
}

#[test]
fn cancelled_reads_keep_the_fragment_charge_and_one_reply() {
    let mut config = Config::default();
    config.limits.max_frame = 3;
    config.limits.max_message = 3;
    let (mut peer, server) = raw_peer(WIDE, &config);
    run(async {
        let (mut rx, mut tx) = server.into_split(End::split);
        // Two legal two-byte fragments exceed the cumulative limit. Cancel
        // after each byte until the continuation length establishes overflow.
        for byte in b"\x02\x82\0\0\0\0ab\x89\x81\0\0\0\0p\x80" {
            peer.raw(std::slice::from_ref(byte)).await;
            assert!(common::poll_times(2, rx.recv()).await.is_none());
        }
        peer.raw(b"\x82").await;
        assert!(matches!(
            rx.recv().await,
            Err(Error::Protocol(ProtocolError::MessageTooBig))
        ));
        assert!(matches!(tx.send("x").await, Err(Error::Closed)));
        drop((rx, tx));
        assert_eq!(peer.next().await, Some(Event::Pong(b"p".into())));
        assert_eq!(
            peer.next().await,
            Some(Event::Close(Some(CloseCode::TOO_BIG.into())))
        );
        assert_eq!(peer.next().await, None);
    });
}

#[test]
fn violations_are_reported_to_both_sides() {
    let mut config = Config::default();
    config.limits.max_frame = 100;
    config.limits.max_message = 100;
    for (bytes, error, code) in [
        (
            &b"\x81\x00"[..],
            ProtocolError::Unmasked,
            CloseCode::PROTOCOL,
        ),
        (
            b"\x81\x81\0\0\0\0\xff",
            ProtocolError::InvalidUtf8,
            CloseCode::INVALID_DATA,
        ),
        (
            b"\x02\x81\0\0\0\0x\x89\x80\0\0\0\0\x80\xe4\0\0\0\0",
            ProtocolError::MessageTooBig,
            CloseCode::TOO_BIG,
        ),
        (
            b"\x01\x81\0\0\0\0\xe2\x8a\x80\0\0\0\0\x80\x80\0\0\0\0",
            ProtocolError::InvalidUtf8,
            CloseCode::INVALID_DATA,
        ),
        (
            b"\x82\xfe\x00\xc8\0\0\0\0",
            ProtocolError::FrameTooBig,
            CloseCode::TOO_BIG,
        ),
    ] {
        let (mut peer, mut server) = raw_peer(WIDE, &config);
        run(async {
            peer.send(Opcode::Text, b"valid").await;
            peer.raw(bytes).await;
            assert_eq!(server.recv().await.unwrap(), Some(text("valid")));
            for _ in 0..2 {
                assert!(matches!(server.recv().await, Err(Error::Protocol(e)) if e == error));
            }
            assert!(matches!(server.send("x").await, Err(Error::Closed)));
            drop(server);
            if error == ProtocolError::MessageTooBig {
                // The ping between fragments precedes the rejected continuation.
                assert_eq!(peer.next().await, Some(Event::Pong(Vec::new())));
            }
            assert_eq!(peer.next().await, Some(Event::Close(Some(code.into()))));
            assert_eq!(peer.next().await, None);
        });
    }
}

#[test]
fn closing_handshake() {
    // Both sides start at the same time.
    let (mut client, mut server) = sockets(WIDE, &Config::default());
    run(async {
        let (a, b) = join(
            client.close(status(CloseCode::NORMAL, "a")),
            server.close(status(CloseCode::GOING_AWAY, "b")),
        )
        .await;
        a.unwrap();
        b.unwrap();
        assert_eq!(client.peer_close().unwrap().reason(), "b");
        assert_eq!(server.peer_close().unwrap().reason(), "a");
    });

    // Messages sent before the peer noticed are still received.
    let (mut client, mut server) = sockets(WIDE, &Config::default());
    run(async {
        client.send("one").await.unwrap();
        client.start_close(None);
        client.flush().await.unwrap();
        server.send("two").await.unwrap();
        server.send("three").await.unwrap();
        let close = async {
            assert_eq!(server.recv().await.unwrap(), Some(text("one")));
            assert_eq!(server.recv().await.unwrap(), None);
            assert_eq!(server.peer_close(), None);
        };
        let receive = async {
            assert_eq!(client.recv().await.unwrap(), Some(text("two")));
            assert_eq!(client.recv().await.unwrap(), Some(text("three")));
            assert_eq!(client.recv().await.unwrap(), None);
        };
        join(close, receive).await;
    });
}

#[test]
fn close_is_bounded_and_eof_is_not_a_close() {
    let mut config = Config::default();
    config.close_timeout = Duration::from_millis(20);
    // Silent peer.
    let (_peer, mut server) = raw_peer(WIDE, &config);
    run(async {
        assert!(matches!(server.close(None).await, Err(Error::CloseTimeout)));
        assert!(matches!(server.recv().await, Err(Error::CloseTimeout)));
    });
    // A peer that keeps sending instead of closing.
    let (mut peer, mut server) = raw_peer(WIDE, &config);
    run(async {
        let flood = async {
            loop {
                peer.send(Opcode::Text, b"more").await;
                ritsu::coop::yield_now().await;
            }
        };
        let close = async {
            assert!(matches!(server.close(None).await, Err(Error::CloseTimeout)));
        };
        race(flood, close).await;
    });
    // A peer that closes but does not take the answer.
    let blocked = Shape {
        capacity: 8,
        step: 8,
        stutter: false,
    };
    let (mut peer, mut server) = raw_peer(blocked, &config);
    run(async {
        assert!(common::poll_times(3, server.send(&[0; 100][..]))
            .await
            .is_none());
        peer.send(Opcode::Close, b"").await;
        // The outcome stays the same.
        for _ in 0..2 {
            assert!(matches!(server.recv().await, Err(Error::CloseTimeout)));
        }
    });
    // EOF between and inside messages.
    for prefix in [&b""[..], b"\x81", b"\x01\x81\0\0\0\0a"] {
        let (mut peer, mut server) = raw_peer(WIDE, &config);
        run(async {
            peer.raw(prefix).await;
            drop(peer);
            assert!(matches!(server.recv().await, Err(Error::Eof)));
        });
    }
    // The peer closed the stream right after its close frame.
    let (mut peer, mut server) = raw_peer(WIDE, &config);
    run(async {
        peer.send(Opcode::Ping, b"").await;
        peer.send(Opcode::Text, b"last").await;
        peer.send(Opcode::Close, b"").await;
        drop(peer);
        assert_eq!(server.recv().await.unwrap(), Some(text("last")));
        assert_eq!(server.recv().await.unwrap(), None);
    });
}

#[test]
fn send_times_out_only_without_progress() {
    let mut config = Config::default();
    config.send_timeout = Some(Duration::from_millis(20));
    let narrow = Shape {
        capacity: 4,
        step: 4,
        stutter: false,
    };
    for divided in [false, true] {
        // The peer never reads.
        let (mut peer, mut server) = raw_peer(narrow, &config);
        let big = [1; 100];
        run(async {
            if divided {
                let (_rx, mut tx) = server.into_split(End::split);
                assert!(matches!(tx.send(&big[..]).await, Err(Error::SendTimeout)));
                assert!(matches!(tx.send("x").await, Err(Error::SendTimeout)));
            } else {
                assert!(matches!(
                    server.send(&big[..]).await,
                    Err(Error::SendTimeout)
                ));
                assert!(matches!(server.send("x").await, Err(Error::SendTimeout)));
                // Input is still readable after output failed.
                let (last, ()) = join(server.recv(), peer.send(Opcode::Close, b"")).await;
                assert_eq!(last.unwrap(), None);
            }
        });
    }

    // The total time is far beyond the limit, but each wait is judged alone. A
    // cancelled send that resumes late gets a new chance.
    let (mut peer, mut server) = raw_peer(narrow, &config);
    run(async {
        assert!(common::poll_times(3, server.send(&[1; 64][..]))
            .await
            .is_none());
        sleep(Duration::from_millis(50)).await;
        let slow = async {
            let mut frames = 0;
            while frames < 1 {
                frames += usize::from(peer.next().await.is_some());
            }
        };
        let (sent, ()) = join(server.flush(), slow).await;
        sent.unwrap();
    });
}

#[test]
fn client_waits_for_the_server_to_close_the_stream() {
    let config = |wait| {
        let mut config = Config::default();
        config.server_close_timeout = wait;
        config
    };
    // The server closes, after data that no longer counts.
    let (a, mut server) = pipe(WIDE);
    let mut client = WebSocket::new(a, Role::Client, config(LONG), vec![]).unwrap();
    run(async {
        let closed = std::cell::Cell::new(false);
        let serve = async {
            Transfer::new(&mut [0; 6][..])
                .read_exact(&mut server)
                .await
                .unwrap();
            let mut send = Transfer::new(&b"\x88\x00"[..]);
            send.write_all(&mut server).await.unwrap();
            sleep(Duration::from_millis(10)).await;
            let mut send = Transfer::new(&b"\xff\xff"[..]);
            send.write_all(&mut server).await.unwrap();
            closed.set(true);
            drop(server);
        };
        // Cancellation neither restarts nor skips the wait.
        client.start_close(None);
        let close = async {
            dropping!(3, client.recv()).unwrap();
            assert!(closed.get());
        };
        join(serve, close).await;
        assert_eq!(client.recv().await.unwrap(), None);
    });
    // The server never closes.
    for wait in [Duration::ZERO, Duration::from_millis(20)] {
        let (mut client, mut server) = sockets(WIDE, &config(wait));
        run(async {
            let (a, b) = join(client.close(None), server.recv()).await;
            a.unwrap();
            assert_eq!(b.unwrap(), None);
        });
    }
}

#[test]
fn handshakes_are_bounded() {
    let mut config = Config::default();
    config.handshake_timeout = Some(Duration::from_millis(20));
    let (_a, b) = pipe(WIDE);
    let (c, _d) = pipe(WIDE);
    run(async {
        let options = ServerOptions::default();
        let server = accept(b, &options, config.clone()).await;
        assert!(matches!(server, Err(Error::HandshakeTimeout)));
        let request = ClientRequest::new("example", "/");
        let client = connect(c, &request, config).await;
        assert!(matches!(client, Err(Error::HandshakeTimeout)));
    });
}

#[test]
fn keepalive() {
    let mut ping = Config::default();
    ping.ping_interval = Some(Duration::from_millis(2));
    ping.idle_timeout = Some(LONG);
    // Pings go out during silence and a live peer answers them.
    let (mut peer, mut server) = raw_peer(WIDE, &ping);
    run(async {
        let talk = async {
            for _ in 0..5 {
                assert_eq!(peer.next().await, Some(Event::Ping(vec![])));
                peer.send(Opcode::Pong, b"").await;
            }
            peer.send(Opcode::Text, b"alive").await;
        };
        let (received, ()) = join(server.recv(), talk).await;
        assert_eq!(received.unwrap(), Some(text("alive")));
    });

    let mut idle = Config::default();
    idle.ping_interval = Some(Duration::from_millis(2));
    idle.idle_timeout = Some(Duration::from_millis(20));
    // A silent peer, which does not even read.
    for shape in [
        WIDE,
        Shape {
            capacity: 1,
            ..WIDE
        },
    ] {
        let (_peer, mut server) = raw_peer(shape, &idle);
        run(async {
            assert!(matches!(server.recv().await, Err(Error::IdleTimeout)));
        });
        let (_peer, server) = raw_peer(shape, &idle);
        run(async {
            let (mut rx, _tx) = server.into_split(End::split);
            assert!(matches!(rx.recv().await, Err(Error::IdleTimeout)));
        });
    }

    // Input that arrived while the application was busy counts, even after the
    // limit and whatever budget is left.
    let mut busy = Config::default();
    busy.idle_timeout = Some(Duration::from_millis(1));
    for spent in 0..=ritsu::coop::DEFAULT_BUDGET {
        let (mut peer, mut server) = raw_peer(WIDE, &busy);
        run(async {
            peer.send(Opcode::Text, b"early").await;
            sleep(Duration::from_millis(3)).await;
            ritsu::coop::yield_now().await;
            for _ in 0..spent {
                ritsu::coop::checkpoint().await;
            }
            assert_eq!(server.recv().await.unwrap(), Some(text("early")));
        });
    }
}

#[test]
fn opening_handshake_over_streams() {
    let options = || {
        let mut options = ServerOptions::default();
        options.protocols = vec!["chat".into()];
        options
    };
    for shape in [TINY, WIDE] {
        let (a, b) = pipe(shape);
        run(async {
            let request = ClientRequest::new("example", "/x").protocol("chat");
            let options = options();
            let open = async {
                let mut client = connect(a, &request, Config::default()).await?;
                assert_eq!(client.recv().await?, Some(text("hello")));
                Ok::<_, Error>(client)
            };
            let (client, server) = join(open, async {
                let mut server = accept(b, &options, Config::default()).await?;
                // Possibly in the same read as the response.
                server.send("hello").await?;
                Ok::<_, Error>(server)
            })
            .await;
            let (client, server) = (client.unwrap(), server.unwrap());
            assert_eq!(client.protocol(), Some("chat"));
            assert_eq!(server.protocol(), Some("chat"));
        });
    }
    // Refused origin.
    let (a, b) = pipe(WIDE);
    run(async {
        let request = ClientRequest::new("example", "/x").origin("https://other");
        let options = options();
        let (client, server) = join(
            connect(a, &request, Config::default()),
            accept(b, &options, Config::default()),
        )
        .await;
        assert!(matches!(server, Err(Error::Rejected(Rejection::Origin))));
        let error = client.unwrap_err();
        assert!(matches!(
            error,
            Error::Handshake(HandshakeError::Status(403))
        ));
    });
    // Malformed request, EOF, and frames sent together with the request.
    let (mut a, b) = pipe(WIDE);
    run(async {
        Transfer::new(&b"BAD\r\n\r\n"[..])
            .write_all(&mut a)
            .await
            .unwrap();
        let result = accept(b, &options(), Config::default()).await;
        assert!(matches!(result, Err(Error::Request(HeadError::StartLine))));
        let mut answer = [0; 12];
        Transfer::new(&mut answer[..])
            .read_exact(&mut a)
            .await
            .unwrap();
        assert_eq!(&answer, b"HTTP/1.1 400");
    });
    let (a, b) = pipe(WIDE);
    run(async {
        drop(a);
        let result = accept(b, &options(), Config::default()).await;
        assert!(matches!(result, Err(Error::Eof)));
    });
    let (mut a, b) = pipe(WIDE);
    run(async {
        let handshake = ClientRequest::new("example", "/").start().unwrap();
        let mut bytes = handshake.request().to_vec();
        bytes.extend(b"\x81\x82\0\0\0\0hi");
        Transfer::new(&bytes[..]).write_all(&mut a).await.unwrap();
        let mut server = accept(b, &options(), Config::default()).await.unwrap();
        assert_eq!(server.recv().await.unwrap(), Some(text("hi")));
    });
}

#[test]
fn futures_can_move_between_threads() {
    fn send<T: Send>(_: T) {}
    let (mut client, server) = sockets(WIDE, &Config::default());
    send(client.recv());
    send(client.send("x"));
    send(client.close(None));
    let (mut rx, mut tx) = server.into_split(End::split);
    send(rx.recv());
    send(tx.send("x"));
    let request = ClientRequest::new("a", "/");
    send(connect(pipe(WIDE).0, &request, Config::default()));
    send(accept(
        pipe(WIDE).0,
        &ServerOptions::default(),
        Config::default(),
    ));
}

/// Holds written bytes back until flush, like a TLS stream may.
struct Held(End, Vec<u8>);
impl AsyncRead for Held {
    async fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(bytes).await
    }
}
impl AsyncWrite for Held {
    async fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.1.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    async fn flush(&mut self) -> std::io::Result<()> {
        while !self.1.is_empty() {
            let count = self.0.write(&self.1).await?;
            self.1.drain(..count);
        }
        self.0.flush().await
    }
}

#[test]
fn handshakes_are_flushed_before_anyone_uses_the_connection() {
    run(async {
        let (a, b) = pipe(WIDE);
        let request = ClientRequest::new("example", "/");
        let options = ServerOptions::default();
        // Neither side sends anything else.
        let (client, server) = ritsu::future::join(
            ritsu_ws::connect(Held(a, Vec::new()), &request, Config::default()),
            ritsu_ws::accept(Held(b, Vec::new()), &options, Config::default()),
        )
        .await;
        client.unwrap();
        server.unwrap();
    });
}
