//! Byte streams, readiness and timers with partial progress and dropped
//! operations.
#![cfg(unix)]

use ritsu::channel::pipe;
use ritsu::io::{
    self, AsyncRead, AsyncWrite, BufReader, BufferPool, CopyState, Listener, Stream, Timer,
    Transfer, UnixStream,
};
use ritsu_stress::adapter::{admit, join, Handle, Outcome, CONSTRUCTORS};
use ritsu_stress::chaos::{block_on, maybe, until};
use ritsu_stress::harness::Tracer;
use ritsu_stress::{explore, model, note, stress, Probe, Probes, Rng, Slot, World};
use std::{
    collections::{BTreeSet, VecDeque},
    io::{ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
enum Op {
    Read,
    Write(Vec<u8>),
}
#[derive(Debug)]
enum Done {
    Read(std::io::Result<Vec<u8>>, usize),
    Written(std::io::Result<usize>),
}
struct Pipe {
    reader: Slot<pipe::Reader>,
    writer: Slot<pipe::Writer>,
    capacity: usize,
    bytes: VecDeque<u8>,
    ended: bool,
    broken: bool,
    next: u8,
}
impl World<'static> for Pipe {
    type Tag = Op;
    type Out = Done;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, Op, Done>) {
        let size = rng.range(1, 6);
        match rng.below(40) {
            0..=18 => {
                let Some(mut reader) = self.reader.lend() else {
                    return;
                };
                probes.start(Op::Read, async move {
                    let mut buffer = vec![0; size];
                    let result = reader.read(&mut buffer).await;
                    Done::Read(result.map(|n| buffer[..n].to_vec()), size)
                });
            }
            19..=37 => {
                let Some(mut writer) = self.writer.lend() else {
                    return;
                };
                let data: Vec<u8> = (0..size as u8).map(|i| self.next.wrapping_add(i)).collect();
                self.next = self.next.wrapping_add(size as u8);
                probes.start(Op::Write(data.clone()), async move {
                    Done::Written(writer.write(&data).await)
                });
            }
            38 => {
                if self.writer.take().is_some() {
                    note(|| "drop writer".into());
                    self.ended = true;
                }
            }
            _ => {
                if self.reader.take().is_some() {
                    note(|| "drop reader".into());
                    self.broken = true;
                    self.bytes.clear();
                }
            }
        }
    }
    fn ready(&mut self, op: Op, done: Done) {
        match (op, done) {
            (Op::Read, Done::Read(result, size)) => {
                let data = result.expect("reads do not fail");
                if data.is_empty() {
                    assert!(self.ended && self.bytes.is_empty(), "early end");
                }
                assert!(data.len() <= size);
                for byte in data {
                    assert_eq!(Some(byte), self.bytes.pop_front(), "wrong byte");
                }
            }
            (Op::Write(data), Done::Written(Ok(count))) => {
                assert!(!self.broken && count > 0 && count <= data.len());
                self.bytes.extend(&data[..count]);
                assert!(self.bytes.len() <= self.capacity, "beyond the capacity");
            }
            (Op::Write(_), Done::Written(Err(error))) => {
                assert_eq!(error.kind(), ErrorKind::BrokenPipe);
                assert!(self.broken);
            }
            pair => panic!("mismatched {pair:?}"),
        }
    }
    fn pending(&mut self, op: &Op) {
        match op {
            Op::Read => assert!(self.bytes.is_empty() && !self.ended, "read sleeps"),
            Op::Write(_) => {
                let full = self.bytes.len() == self.capacity;
                assert!(full && !self.broken, "write sleeps");
            }
        }
    }
}

#[test]
fn pipe_model() {
    model("pipe_model", 150, |rng, steps| {
        let capacity = rng.range(1, 9);
        let (reader, writer) = pipe::pipe(capacity);
        let mut world = Pipe {
            reader: Slot::new(reader),
            writer: Slot::new(writer),
            capacity,
            bytes: VecDeque::new(),
            ended: false,
            broken: false,
            next: 0,
        };
        explore(&mut world, rng, steps);
    });
}

fn pattern(seed: u64, len: usize) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    (0..len).map(|_| rng.next_u64() as u8).collect()
}

/// Write everything in chunks. Transfer keeps the progress of dropped writes.
async fn send(rng: &mut Rng, sink: &mut impl AsyncWrite, data: &[u8]) {
    let mut rest = data;
    while !rest.is_empty() {
        let (chunk, tail) = rest.split_at(rng.range(1, rest.len()));
        let mut transfer = Transfer::new(chunk);
        loop {
            match maybe(rng, transfer.write_all(sink)).await {
                Some(result) => break result.unwrap(),
                None => note(|| format!("write dropped at {}", transfer.position())),
            }
        }
        assert_eq!(transfer.position(), chunk.len());
        rest = tail;
    }
}

/// Read `len` bytes in chunks and then the end of the stream.
async fn receive(rng: &mut Rng, source: &mut impl AsyncRead, len: usize) -> Vec<u8> {
    let mut data = vec![0; len];
    let mut at = 0;
    while at < len {
        let end = rng.range(at + 1, len);
        let mut transfer = Transfer::new(&mut data[at..end]);
        while maybe(rng, transfer.read_exact(source))
            .await
            .map(Result::unwrap)
            .is_none()
        {}
        at = end;
    }
    let mut extra = [0; 3];
    loop {
        if let Some(result) = maybe(rng, source.read(&mut extra)).await {
            assert_eq!(result.unwrap(), 0, "data after the end");
            break data;
        }
    }
}

trait Duplex: AsyncRead + AsyncWrite + Send + 'static {
    fn end(&self);
}
impl Duplex for Stream {
    fn end(&self) {
        self.shutdown(Shutdown::Write).unwrap();
    }
}
impl Duplex for UnixStream {
    fn end(&self) {
        self.shutdown(Shutdown::Write).unwrap();
    }
}

fn finish<T: Send + 'static>(handle: Handle<T>) -> T {
    match block_on(join(handle)) {
        Outcome::Done(value) => value,
        Outcome::Stopped => panic!("a task failed"),
    }
}

/// One side sends and closes its half. Then the other side answers.
async fn conversation(
    mut rng: Rng,
    mut stream: impl Duplex,
    first: bool,
    seeds: [(u64, usize); 2],
) {
    for (turn, (seed, len)) in seeds.into_iter().enumerate() {
        if (turn == 0) == first {
            send(&mut rng, &mut stream, &pattern(seed, len)).await;
            stream.end();
        } else {
            let data = receive(&mut rng, &mut stream, len).await;
            assert!(data == pattern(seed, len), "the bytes changed");
        }
    }
}

fn size(rng: &mut Rng) -> usize {
    match rng.below(4) {
        0 => rng.below(3),
        1 => rng.below(1_000),
        2 => rng.below(20_000),
        _ => rng.below(600_000),
    }
}

fn pairs<S: Duplex>(rng: &mut Rng, mut open: impl FnMut(&mut Rng) -> (S, S)) {
    let (name, make) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
    note(|| format!("Runtime::{name}"));
    let runtime = make(rng.range(1, 3), 32).unwrap();
    let mut tasks = Vec::new();
    for _ in 0..rng.range(1, 6) {
        let (left, right) = open(rng);
        let seeds = [(rng.next_u64(), size(rng)), (rng.next_u64(), size(rng))];
        for (stream, first) in [(left, true), (right, false)] {
            let mut talk = Some(conversation(rng.fork(), stream, first, seeds));
            let spawner = runtime.spawner();
            tasks.push(block_on(admit(&spawner, move || talk.take().unwrap())));
        }
    }
    tasks.into_iter().for_each(finish);
    runtime.shutdown();
}

#[test]
fn unix_conversations() {
    stress("unix_conversations", |rng| {
        pairs(rng, |_| UnixStream::pair().unwrap());
    });
}

/// Loopback connections use up local ports, so wait for some to return.
fn retry<T>(mut open: impl FnMut() -> std::io::Result<T>) -> T {
    loop {
        match open() {
            Ok(value) => return value,
            Err(error) if error.kind() == ErrorKind::AddrNotAvailable => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => panic!("{error}"),
        }
    }
}

fn local() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}

#[test]
fn tcp_conversations() {
    stress("tcp_conversations", |rng| {
        let listener = Listener::bind(local()).unwrap();
        let address = listener.local_addr().unwrap();
        pairs(rng, |rng| {
            let client = retry(|| block_on(Stream::connect(address)));
            // A dropped accept must leave the connection in the queue.
            let server = loop {
                if let Some(result) = block_on(maybe(rng, listener.accept())) {
                    break result.unwrap().0;
                }
            };
            (client, server)
        });
    });
}

/// Both directions at once on one descriptor, with small socket buffers full.
#[test]
fn full_duplex() {
    stress("full_duplex", |rng| {
        let (left, right) = std::os::unix::net::UnixStream::pair().unwrap();
        let ends = [left, right].map(|end| {
            end.set_nonblocking(true).unwrap();
            io::Async::new(end).unwrap()
        });
        let seeds = [rng.next_u64(), rng.next_u64()];
        let len = rng.range(1, 300_000);
        let threads: Vec<_> = ends
            .into_iter()
            .enumerate()
            .map(|(side, end)| {
                let (mut a, mut b) = (rng.fork(), rng.fork());
                std::thread::spawn(move || {
                    let output = pattern(seeds[side], len);
                    let write = async {
                        let mut at = 0;
                        while at < len {
                            let stop = a.range(at + 1, len);
                            let step = end.write_with(|mut s| s.write(&output[at..stop]));
                            if let Some(count) = maybe(&mut a, step).await {
                                at += count.unwrap();
                            }
                        }
                        end.get_ref().shutdown(Shutdown::Write).unwrap();
                    };
                    let read = async {
                        let mut input: Vec<u8> = Vec::new();
                        let mut buffer = [0; 5000];
                        loop {
                            let stop = b.range(1, buffer.len());
                            let step = end.read_with(|mut s| s.read(&mut buffer[..stop]));
                            match maybe(&mut b, step).await.map(Result::unwrap) {
                                Some(0) => break input,
                                Some(count) => input.extend(&buffer[..count]),
                                None => {}
                            }
                        }
                    };
                    let ((), input) = block_on(ritsu::future::join(write, read));
                    assert!(input == pattern(seeds[1 - side], len), "the bytes changed");
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    });
}

/// Connections announce themselves. Dropped accepts may not swallow any.
#[test]
fn accept_keeps_every_connection() {
    stress("accept_keeps_every_connection", |rng| {
        let listener = Listener::bind(local()).unwrap();
        let address = listener.local_addr().unwrap();
        let count = rng.range(1, 20) as u8;
        let clients = std::thread::spawn(move || {
            for id in 0..count {
                let mut stream = retry(|| TcpStream::connect(address));
                stream.write_all(&[id]).unwrap();
            }
        });
        let mut ids = BTreeSet::new();
        while ids.len() < count.into() {
            let Some(result) = block_on(maybe(rng, listener.accept())) else {
                continue;
            };
            let mut stream = result.unwrap().0;
            let mut id = [0];
            block_on(stream.read_exact(&mut id)).unwrap();
            assert!(ids.insert(id[0]), "accepted twice");
        }
        clients.join().unwrap();
    });
}

fn wake<T>(probe: &mut Probe<'_, T>, fresh: bool) -> T {
    loop {
        until(|| probe.woken());
        // An event can be older than the last poll, so pending is possible.
        if let std::task::Poll::Ready(value) = probe.poll(fresh) {
            return value;
        }
    }
}

/// Many idle connections, polled by hand, while other threads try to stop the
/// shared readiness and timer threads. Data must wake the latest waker.
#[test]
fn idle_connections_and_driver_restarts() {
    stress("idle_connections_and_driver_restarts", |rng| {
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            struct Stop<'a>(&'a AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            scope.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    io::shutdown_idle_reactor().unwrap();
                    io::shutdown_idle_timer().unwrap();
                    std::thread::yield_now();
                }
            });
            let workers: Vec<_> = (0..rng.range(1, 3))
                .map(|_| {
                    let mut rng = rng.fork();
                    let tracer = Tracer::current();
                    scope.spawn(move || {
                        tracer.enter();
                        for _ in 0..rng.range(1, 4) {
                            idle(&mut rng);
                        }
                    })
                })
                .collect();
            let _stop = Stop(&stop);
            for worker in workers {
                worker.join().unwrap();
            }
        });
    });
}

fn idle(rng: &mut Rng) {
    let count = rng.range(1, 24);
    note(|| format!("{count} idle connections"));
    let mut near = Vec::new();
    let mut far = Vec::new();
    for _ in 0..count {
        let (a, b) = UnixStream::pair().unwrap();
        near.push(Slot::new(a));
        far.push(b);
    }
    let read = |slot: &Slot<UnixStream>| {
        let mut stream = slot.lend().unwrap();
        Probe::new(async move {
            let mut byte = [0];
            let count = stream.read(&mut byte).await.unwrap();
            (count, byte[0])
        })
    };
    let mut probes: Vec<_> = near.iter().map(read).collect();
    for probe in &mut probes {
        assert!(probe.poll(true).is_pending());
    }
    for value in 0..rng.below(40) as u8 {
        let index = rng.below(count);
        match rng.below(4) {
            0 => {
                // Replace the waker or the whole operation while idle.
                if rng.chance(50) {
                    assert!(probes[index].poll(true).is_pending());
                } else {
                    note(|| format!("drop read {index}"));
                    let old = std::mem::replace(&mut probes[index], Probe::new(async { (0, 0) }));
                    drop(old);
                    probes[index] = read(&near[index]);
                    assert!(probes[index].poll(true).is_pending());
                }
            }
            1 => {
                let mut timer = Probe::new(io::sleep(Duration::from_micros(rng.below(300) as u64)));
                if timer.poll(true).is_pending() {
                    wake(&mut timer, rng.chance(50));
                }
            }
            _ => {
                note(|| format!("send {value} to {index}"));
                block_on(far[index].write(&[value])).unwrap();
                let fresh = rng.chance(50);
                assert_eq!(wake(&mut probes[index], fresh), (1, value));
                probes[index] = read(&near[index]);
                assert!(probes[index].poll(true).is_pending());
            }
        }
    }
    // The end of each stream is an event too.
    drop(far);
    for probe in &mut probes {
        assert_eq!(wake(probe, true).0, 0);
    }
}

#[test]
fn timers_fire_after_their_deadline() {
    stress("timers_fire_after_their_deadline", |rng| {
        let micros = |rng: &mut Rng| Duration::from_micros(rng.below(3000) as u64);
        let mut timers = Vec::new();
        for _ in 0..rng.range(1, 60) {
            let deadline = Instant::now() + micros(rng);
            let mut timer = Box::pin(Timer::at(deadline));
            let mut limit = deadline;
            if rng.chance(30) {
                // Move the deadline after it was registered.
                let _ = Probe::new(timer.as_mut()).poll(true);
                limit = Instant::now() + micros(rng);
                timer.set_at(limit);
            }
            let mut timer = Probe::new(timer);
            if timer.poll(true).is_ready() {
                assert!(Instant::now() >= limit, "fired early");
            } else {
                timers.push((limit, timer));
            }
        }
        while !timers.is_empty() {
            let (deadline, mut timer) = timers.swap_remove(rng.below(timers.len()));
            if rng.chance(70) {
                wake(&mut timer, rng.chance(50));
                assert!(Instant::now() >= deadline, "fired early");
            }
        }
    });
}

/// Copy between pipes and split lines, dropping the operations on the way.
#[test]
fn copy_and_lines() {
    stress("copy_and_lines", |rng| {
        let (source, mut input) = pipe::pipe(rng.range(1, 40));
        let (output, mut sink) = pipe::pipe(rng.range(1, 40));
        let lines: Vec<Vec<u8>> = (0..rng.range(1, 30))
            .map(|_| {
                let len = rng.below(30);
                let mut line: Vec<u8> = (0..len).map(|_| b'a' + rng.below(26) as u8).collect();
                line.push(b'\n');
                line
            })
            .collect();
        let text = lines.concat();
        let (mut a, mut b, mut c) = (rng.fork(), rng.fork(), rng.fork());
        let pool = BufferPool::new(1, b.range(1, 30)).unwrap();
        let buffer = pool.try_acquire().unwrap();
        let capacity = c.range(1, 20);
        let write = async {
            send(&mut a, &mut input, &text).await;
            drop(input);
        };
        let copy = async {
            let mut source = source;
            let mut state = CopyState::new(buffer).unwrap();
            loop {
                if let Some(total) = maybe(&mut b, state.run(&mut source, &mut sink)).await {
                    assert_eq!(total.unwrap(), text.len() as u64);
                    break;
                }
            }
            assert!(state.pending().is_empty());
            drop(sink);
        };
        let split = async {
            let mut reader = BufReader::with_capacity(capacity, output).unwrap();
            for line in &lines {
                let mut found = Vec::new();
                while maybe(&mut c, reader.read_until(b'\n', &mut found, 100))
                    .await
                    .map(Result::unwrap)
                    .is_none()
                {}
                assert_eq!(&found, line);
            }
            let mut rest = Vec::new();
            reader.read_until(b'\n', &mut rest, 100).await.unwrap();
            assert!(rest.is_empty(), "bytes after the end");
        };
        block_on(async {
            ritsu::future::join(write, ritsu::future::join(copy, split)).await;
        });
    });
}
