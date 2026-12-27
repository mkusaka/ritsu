//! Split streams, hand-polled readiness, datagrams and connection setup.
#![cfg(unix)]

use ritsu::Runtime;
use ritsu::{
    io::{
        Async, AsyncRead, AsyncWrite, OwnedReadHalf, OwnedWriteHalf, PollRead, PollState,
        PollWrite, TcpListener, TcpStream, Transfer, UdpSocket, UnixDatagram, UnixStream,
    },
    time,
};
use ritsu_stress::adapter::{admit, join, Handle, CONSTRUCTORS};
use ritsu_stress::chaos::{block_on, cut, maybe, until};
use ritsu_stress::harness::{enough, Tracer};
use ritsu_stress::socket::{allow_tcp, local_ports, loopback, tcp_pair, Door, Temp};
use ritsu_stress::{note, stress, Probe, Rng};
use std::{
    future::{poll_fn, Future},
    io::{ErrorKind, Read, Write},
    net::Shutdown,
    sync::Arc,
    time::{Duration, Instant},
};

fn runtimes(rng: &mut Rng) -> Vec<Runtime> {
    let mut start = || {
        let (name, make) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
        note(|| format!("Runtime::{name}"));
        make(rng.range(1, 3), 32).unwrap()
    };
    vec![start(), start()]
}

/// Submit to one of the runtimes. There is always room.
fn go<F>(runtimes: &[Runtime], rng: &mut Rng, future: F) -> Handle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let mut future = Some(future);
    let spawner = runtimes[rng.below(runtimes.len())].spawner();
    block_on(admit(&spawner, move || future.take().unwrap()))
}

fn finish<T: Send + 'static>(handle: Handle<T>) -> T {
    block_on(join(handle)).expect("a task failed")
}

fn pattern(seed: u64, len: usize) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    (0..len).map(|_| rng.next_u64() as u8).collect()
}

/// Write some bytes with a random method and return how many were taken.
async fn write_some(rng: &mut Rng, sink: &mut (impl PollWrite + AsyncWrite), data: &[u8]) -> usize {
    let mut state = PollState::new();
    match rng.below(3) {
        0 => {
            let mut transfer = Transfer::new(data);
            if let Some(result) = maybe(rng, transfer.write_all(sink)).await {
                result.unwrap();
            }
            transfer.position()
        }
        1 => {
            let step = poll_fn(|cx| sink.poll_write(&mut state, cx, data));
            maybe(rng, step).await.map_or(0, Result::unwrap)
        }
        _ => {
            let (a, b) = data.split_at(rng.below(data.len() + 1));
            let parts = [std::io::IoSlice::new(a), std::io::IoSlice::new(b)];
            let step = poll_fn(|cx| sink.poll_write_vectored(&mut state, cx, &parts));
            maybe(rng, step).await.map_or(0, Result::unwrap)
        }
    }
}

/// Write `data` through a half that moves between runtimes.
async fn write_part<H: PollWrite + AsyncWrite>(mut rng: Rng, mut half: H, data: Vec<u8>) -> H {
    let mut at = 0;
    while at < data.len() {
        let end = rng.range(at + 1, data.len());
        at += write_some(&mut rng, &mut half, &data[at..end]).await;
        if rng.chance(20) {
            half.flush().await.unwrap();
        }
    }
    half
}

async fn read_part<H: PollRead>(mut rng: Rng, mut half: H, len: usize) -> (H, Vec<u8>) {
    let mut data = Vec::new();
    let mut buffer = vec![0; 10_000];
    let mut state = PollState::new();
    while data.len() < len {
        let size = rng.range(1, buffer.len()).min(len - data.len());
        let step = poll_fn(|cx| half.poll_read(&mut state, cx, &mut buffer[..size]));
        if let Some(count) = maybe(&mut rng, step).await {
            let count = count.unwrap();
            assert!(count > 0, "the stream ended early");
            data.extend(&buffer[..count]);
        }
        if rng.chance(20) {
            state = PollState::new();
        }
    }
    (half, data)
}

macro_rules! split_streams {
    ($name:ident, $stream:ty, $tcp:literal, $pair:expr) => {
        #[test]
        fn $name() {
            type Halves = (OwnedReadHalf<$stream>, OwnedWriteHalf<$stream>);
            stress(stringify!($name), |rng| {
                if $tcp && !allow_tcp(1) {
                    return enough();
                }
                let runtimes = runtimes(rng);
                let (a, b): ($stream, $stream) = $pair;
                let mut ends: [Option<Halves>; 2] = [Some(a.into_split()), Some(b.into_split())];
                // Every round runs all four halves at once, wherever.
                for round in 0..rng.range(1, 4) {
                    let len = rng.range(1, 200_000);
                    let seeds = [rng.next_u64(), rng.next_u64()];
                    note(|| format!("round {round} with {len} bytes each way"));
                    let mut tasks = Vec::new();
                    for (side, end) in ends.iter_mut().enumerate() {
                        let (reader, writer) = end.take().unwrap();
                        let dice = (rng.fork(), rng.fork());
                        let data = pattern(seeds[side], len);
                        tasks.push((
                            go(&runtimes, rng, read_part(dice.0, reader, len)),
                            go(&runtimes, rng, write_part(dice.1, writer, data)),
                        ));
                    }
                    for (side, (read, write)) in tasks.into_iter().enumerate() {
                        let (reader, data) = finish(read);
                        assert!(data == pattern(seeds[1 - side], len), "the bytes changed");
                        ends[side] = Some((reader, finish(write)));
                    }
                    if rng.chance(30) {
                        // Halves of different streams come back unchanged.
                        let [Some((r0, w0)), Some((r1, w1))] = ends else {
                            unreachable!()
                        };
                        let error = r0.reunite(w1).err().expect("different streams");
                        let (r0, w1) = (error.0, error.1);
                        let error = w0.reunite(r1).err().expect("different streams");
                        let (r1, w0) = (error.0, error.1);
                        ends = [Some((r0, w0)), Some((r1, w1))];
                    }
                    if rng.chance(50) {
                        // Reuniting does not end either direction.
                        ends = ends.map(|end| {
                            let (reader, writer) = end.unwrap();
                            let mut stream: $stream = reader.reunite(writer).unwrap();
                            drop(stream.split());
                            Some(stream.into_split())
                        });
                    }
                }
                let [Some((mut r0, mut w0)), Some((mut r1, w1))] = ends else {
                    unreachable!()
                };
                note(|| "end one direction".into());
                match rng.below(3) {
                    0 => block_on(w0.close_write()).unwrap(),
                    1 => w0.shutdown().unwrap(),
                    _ => {
                        // This one keeps the direction open.
                        w0.forget();
                        let mut early = Probe::new(async { r1.read(&mut [0]).await });
                        assert!(early.poll(true).is_pending(), "forget ended the direction");
                        drop(early);
                        drop(w1);
                        assert_eq!(block_on(r0.read(&mut [0])).unwrap(), 0);
                        drop(r0);
                        assert_eq!(block_on(r1.read(&mut [0])).unwrap(), 0);
                        return;
                    }
                }
                assert_eq!(block_on(r1.read(&mut [0])).unwrap(), 0);
                assert!(block_on(w0.write(&[1])).is_err(), "wrote after the end");
                block_on(w0.close_write()).expect("closing twice has no effect");
                // The other direction still works, and a drop ends it.
                let w1 = block_on(write_part(rng.fork(), w1, vec![7; 100]));
                drop(w1);
                let mut rest = vec![0; 100];
                block_on(r0.read_exact(&mut rest)).unwrap();
                assert_eq!(rest, [7; 100]);
                assert_eq!(block_on(r0.read(&mut rest)).unwrap(), 0);
            });
        }
    };
}
split_streams!(split_unix, UnixStream, false, UnixStream::pair().unwrap());
split_streams!(split_tcp, TcpStream, true, block_on(tcp_pair()));

/// Tasks share a descriptor. Each polls with a state of its own.
#[test]
fn shared_descriptor() {
    stress("shared_descriptor", |rng| {
        let runtimes = runtimes(rng);
        let (left, right) = std::os::unix::net::UnixStream::pair().unwrap();
        let [left, right] = [left, right].map(|end| Arc::new(Async::new(end).unwrap()));
        let writers = rng.range(1, 4);
        let each = rng.range(1, 20_000);
        let mut writes = Vec::new();
        let mut reads = Vec::new();
        for id in 0..writers {
            let (end, mut dice) = (left.clone(), rng.fork());
            writes.push(go(&runtimes, rng, async move {
                let mut state = PollState::new();
                let mut left = each;
                while left > 0 {
                    let data = vec![id as u8; dice.range(1, left)];
                    let write =
                        poll_fn(|cx| end.poll_write_with(&mut state, cx, |mut s| s.write(&data)));
                    if let Some(count) = maybe(&mut dice, write).await {
                        left -= count.unwrap();
                    }
                }
            }));
        }
        for _ in 0..rng.range(1, 4) {
            let (end, mut dice) = (right.clone(), rng.fork());
            reads.push(go(&runtimes, rng, async move {
                let mut state = PollState::new();
                let mut counts = [0; 4];
                let mut buffer = [0; 3000];
                loop {
                    let size = dice.range(1, buffer.len());
                    let read = poll_fn(|cx| {
                        end.poll_read_with(&mut state, cx, |mut s| s.read(&mut buffer[..size]))
                    });
                    match maybe(&mut dice, read).await.map(Result::unwrap) {
                        Some(0) => break counts,
                        Some(count) => {
                            buffer[..count]
                                .iter()
                                .for_each(|&id| counts[usize::from(id)] += 1);
                        }
                        None if dice.chance(30) => state = PollState::new(),
                        None => {}
                    }
                }
            }));
        }
        writes.into_iter().for_each(finish);
        left.get_ref().shutdown(Shutdown::Write).unwrap();
        let mut total = [0; 4];
        for read in reads {
            let counts: [usize; 4] = finish(read);
            total
                .iter_mut()
                .zip(counts)
                .for_each(|(sum, count)| *sum += count);
        }
        for (id, count) in total.into_iter().enumerate() {
            assert_eq!(
                count,
                if id < writers { each } else { 0 },
                "bytes of writer {id}"
            );
        }
    });
}

/// One byte must notify every pending state, not only one.
#[test]
fn every_state_is_notified() {
    stress("every_state_is_notified", |rng| {
        let (left, mut right) = std::os::unix::net::UnixStream::pair().unwrap();
        let end = Async::new(left).unwrap();
        let mut probes = Vec::new();
        for _ in 0..rng.range(1, 6) {
            let end = &end;
            let mut state = PollState::new();
            let mut probe = Probe::new(poll_fn(move |cx| {
                end.poll_read_with(&mut state, cx, |mut s| s.read(&mut [0; 1]))
            }));
            assert!(probe.poll(true).is_pending());
            if rng.chance(50) {
                assert!(probe.poll(true).is_pending());
            }
            probes.push(probe);
        }
        for _ in 0..rng.below(probes.len()) {
            drop(probes.swap_remove(rng.below(probes.len())));
        }
        let mut bytes = rng.range(1, 3);
        right.write_all(&vec![1; bytes]).unwrap();
        for probe in &probes {
            until(|| probe.woken());
        }
        // The bytes serve some of them. The others wait again.
        for probe in &mut probes {
            if probe.poll(true).is_ready() {
                bytes -= 1;
            } else {
                assert_eq!(bytes, 0, "a read slept next to data");
            }
        }
    });
}

/// Both ends close at once, or one of them has unread data.
#[test]
fn graceful_close() {
    stress("graceful_close", |rng| {
        let (extra, limit) = (rng.below(50_000), rng.below(50_000));
        note(|| format!("{extra} unread bytes, limit {limit}"));
        let peer_waits = rng.chance(20);
        macro_rules! run {
            ($pair:expr) => {{
                let (near, mut far) = $pair;
                let deadline =
                    Instant::now() + Duration::from_secs(if peer_waits { 0 } else { 60 });
                let peer = std::thread::spawn(move || {
                    block_on(async {
                        // The reader may give up early and reset the stream.
                        let sent = far.write_all(&vec![1; extra]).await;
                        if peer_waits {
                            return Some(far);
                        }
                        let closed = far.close_gracefully(0, deadline).await;
                        if extra <= limit {
                            sent.expect("nobody stopped reading");
                            assert_eq!(closed.expect("a clean end"), 0);
                        }
                        None
                    })
                });
                let result = block_on(near.close_gracefully(limit, deadline));
                match result {
                    Err(error) if peer_waits && error.kind() == ErrorKind::TimedOut => {}
                    Err(error) => {
                        assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
                        assert!(extra > limit, "{error}");
                    }
                    Ok(count) => {
                        assert!(!peer_waits, "closed without the end of the peer");
                        assert_eq!(count, extra);
                        assert!(extra <= limit);
                    }
                }
                drop(peer.join().unwrap());
            }};
        }
        if rng.chance(5) && allow_tcp(1) {
            run!(block_on(tcp_pair()))
        } else {
            run!(UnixStream::pair().unwrap())
        }
    });
}

/// A packet that carries its number twice.
fn packet(rng: &mut Rng, id: u32) -> Vec<u8> {
    let mut data = id.to_le_bytes().to_vec();
    data.resize(rng.range(4, 1500), id as u8);
    data
}
fn number(data: &[u8]) -> u32 {
    let id = u32::from_le_bytes(data[..4].try_into().unwrap());
    assert!(
        data[4..].iter().all(|&byte| byte == id as u8),
        "a mixed packet"
    );
    id
}

/// Local packets are neither lost, reordered, split nor joined, also when the
/// queue of the receiver is full.
#[test]
fn unix_datagrams() {
    stress("unix_datagrams", |rng| {
        let runtimes = runtimes(rng);
        let temp = Temp::new();
        let path = temp.0.join("inbox");
        let named = rng.chance(50);
        let count = rng.range(1, 200) as u32;
        let (sender, receiver) = if named {
            (
                UnixDatagram::unbound().unwrap(),
                UnixDatagram::bind(&path).unwrap(),
            )
        } else {
            UnixDatagram::pair().unwrap()
        };
        let mut dice = rng.fork();
        let write = go(&runtimes, rng, async move {
            let mut sent = Vec::new();
            for id in 0..count {
                let data = packet(&mut dice, id);
                let result = if named {
                    maybe(&mut dice, sender.send_to(&data, &path)).await
                } else {
                    maybe(&mut dice, sender.send(&data)).await
                };
                // A dropped send has sent nothing.
                if let Some(result) = result {
                    assert_eq!(result.unwrap(), data.len(), "part of a packet");
                    sent.push(id);
                }
            }
            let end = u32::MAX.to_le_bytes();
            let result = if named {
                sender.send_to(&end, &path).await
            } else {
                sender.send(&end).await
            };
            assert_eq!(result.unwrap(), 4);
            sent
        });
        let mut dice = rng.fork();
        let read = go(&runtimes, rng, async move {
            let mut received = Vec::new();
            let mut buffer = [0; 2000];
            loop {
                if let Some(size) = maybe(&mut dice, receiver.recv(&mut buffer)).await {
                    match number(&buffer[..size.unwrap()]) {
                        u32::MAX => break received,
                        id => received.push(id),
                    }
                }
            }
        });
        assert_eq!(finish(read), finish(write));
    });
}

/// UDP may drop packets, so every request is repeated until its answer.
#[test]
fn udp_requests() {
    stress("udp_requests", |rng| {
        let server = UdpSocket::bind(loopback()).unwrap();
        let address = server.local_addr().unwrap();
        let stop = ritsu::sync::CancellationToken::new();
        let token = stop.clone();
        let mut dice = rng.fork();
        let echo = std::thread::spawn(move || {
            let work = async {
                let mut buffer = [0; 2000];
                loop {
                    if dice.chance(20) {
                        // Looking at a packet leaves it there.
                        let _ = maybe(&mut dice, server.peek_from(&mut [0; 10])).await;
                    }
                    let receive = server.recv_from(&mut buffer);
                    if let Some(result) = maybe(&mut dice, receive).await {
                        let (size, from) = result.unwrap();
                        number(&buffer[..size]);
                        let _ = server.send_to(&buffer[..size], from).await;
                    }
                }
            };
            block_on(ritsu::future::race(work, token.cancelled()));
        });
        let client = UdpSocket::bind(loopback()).unwrap();
        let connected = rng.chance(50);
        if connected {
            client.connect(address).unwrap();
        }
        block_on(async {
            for id in 0..rng.range(1, 20) as u32 {
                let data = packet(rng, id);
                let mut buffer = [0; 2000];
                loop {
                    let sent = if connected {
                        client.send(&data).await
                    } else {
                        client.send_to(&data, address).await
                    };
                    assert_eq!(sent.unwrap(), data.len());
                    let answer = async {
                        if connected {
                            client.recv(&mut buffer).await
                        } else {
                            let (size, from) = client.recv_from(&mut buffer).await?;
                            assert_eq!(from, address);
                            Ok(size)
                        }
                    };
                    let limit = Duration::from_millis(rng.range(1, 20) as u64);
                    if let Ok(size) = time::timeout(limit, answer).await {
                        // An older answer can still be in the queue.
                        if number(&buffer[..size.unwrap()]) == id {
                            break;
                        }
                    }
                }
            }
        });
        stop.cancel();
        echo.join().unwrap();
    });
}

#[test]
fn connect_any_takes_the_first_that_answers() {
    stress("connect_any_takes_the_first_that_answers", |rng| {
        if !allow_tcp(2) {
            return enough();
        }
        let listeners: Vec<_> = (0..rng.below(4))
            .map(|_| TcpListener::bind(loopback()).unwrap())
            .collect();
        let mut addresses = Vec::new();
        let mut expected = None;
        for listener in &listeners {
            for _ in 0..rng.below(3) {
                // Nobody listens on the address of a closed listener.
                let gone = TcpListener::bind(loopback()).unwrap().local_addr().unwrap();
                if listeners.iter().all(|l| l.local_addr().unwrap() != gone) {
                    addresses.push(gone);
                }
            }
            let address = listener.local_addr().unwrap();
            addresses.push(address);
            expected.get_or_insert(address);
        }
        let limit = Duration::from_secs(30);
        if rng.chance(30) {
            // A dropped attempt must not disturb the next one.
            drop(block_on(maybe(
                rng,
                TcpStream::connect_any(&addresses, limit),
            )));
        }
        let connected = local_ports(block_on(TcpStream::connect_any(&addresses, limit)));
        match (connected, expected) {
            (Ok(stream), Some(address)) => {
                assert_eq!(stream.peer_addr().unwrap(), address, "not the first");
            }
            (Err(error), None) => assert_eq!(error.kind(), ErrorKind::InvalidInput),
            (Err(error), Some(_)) => panic!("{error}"),
            (Ok(_), None) => panic!("connected to nobody"),
        }
        let dead: Vec<_> = (0..rng.range(1, 3))
            .map(|_| TcpListener::bind(loopback()).unwrap().local_addr().unwrap())
            .collect();
        assert!(block_on(TcpStream::connect_any(&dead, limit)).is_err());
    });
}

/// The other side goes away at any moment, also before it accepted. Every
/// operation must then end with an error or the end of the stream.
#[test]
fn vanishing_peers() {
    stress("vanishing_peers", |rng| {
        // At most six clients with five connections each.
        let door = Door::open(rng.chance(1) && allow_tcp(30));
        let dialer = door.dialer();
        let clients: Vec<_> = (0..rng.range(1, 6))
            .map(|id| {
                let (mut rng, tracer) = (rng.fork(), Tracer::current());
                let dialer = dialer.clone();
                std::thread::spawn(move || {
                    tracer.enter();
                    block_on(async {
                        for _ in 0..rng.range(1, 5) {
                            note(|| format!("client {id} connects"));
                            let Ok(mut stream) = dialer.connect().await else {
                                note(|| format!("client {id} was refused"));
                                continue;
                            };
                            note(|| format!("client {id} writes"));
                            let data = vec![1; rng.range(1, 2000)];
                            let sent = Transfer::new(&data[..]).write_all(&mut stream).await;
                            note(|| format!("client {id} wrote: {sent:?}"));
                            let mut buffer = [0; 100];
                            loop {
                                // While a Unix listener closes, macOS can leave
                                // a connection without a peer that never ends.
                                // That also happens without ritsu.
                                let limit = Duration::from_secs(2);
                                let read = stream.read(&mut buffer);
                                let Ok(result) = time::timeout(limit, read).await else {
                                    let again = cut(stream.read(&mut buffer), 0).await;
                                    assert!(again.is_none(), "missed wake: the read was ready");
                                    break;
                                };
                                if !result.is_ok_and(|count| count > 0) {
                                    break;
                                }
                            }
                            note(|| format!("client {id} is done"));
                        }
                    });
                })
            })
            .collect();
        let accepted = rng.below(6);
        block_on(async {
            for _ in 0..accepted {
                // Clients may already have finished.
                let wait = Duration::from_micros(rng.below(400) as u64);
                let Ok(result) = time::timeout(wait, door.accept()).await else {
                    continue;
                };
                let mut stream = result.unwrap();
                note(|| "accepted".into());
                if rng.chance(50) {
                    let mut buffer = vec![0; rng.range(1, 3000)];
                    let _ = maybe(rng, stream.read(&mut buffer)).await;
                }
                if rng.chance(50) {
                    let _ = maybe(rng, stream.write(&[2; 50])).await;
                }
            }
        });
        note(|| "the listener closes".into());
        drop(door);
        for client in clients {
            client.join().unwrap();
        }
    });
}
