// A scripted peer against the production connection. The bytes of a fuzzer become frames,
// raw input, short reads and writes, late flushes, time and handlers. The unit tests and
// the target h2_driver in /fuzz include this file, so nothing here needs cfg(test).
use super::{
    driver::{Driver, Millis},
    frame::PREFACE,
    mail::{block, Endpoint, Piece, Server, BASE, HEAD, MIB},
    PAGE,
};
use crate::{Response, ServeConfig};
use ritsu::{
    coop::yield_now,
    io::{PollRead, PollState, PollWrite},
    sim::Clock,
    sync::CancellationToken,
    Runtime,
};
use ritsu_http_proto::{Headers, Method, Status};
use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
    future::{pending, poll_fn, Future},
    io::{self, IoSlice},
    pin::pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc, Mutex, MutexGuard, OnceLock,
    },
    task::{Context, Poll, Wake, Waker},
};

/// Park the real driver without the accept loop for the allocation census.
#[cfg(feature = "scripted-peer")]
pub async fn idle_driver(io: impl PollRead + PollWrite + 'static) {
    static SERVER: OnceLock<Arc<Server>> = OnceLock::new();
    let server = SERVER.get_or_init(|| Arc::new(Server(Default::default(), usize::MAX)));
    let driver = Driver::new(io, runtime().spawner(), server.clone(), 1).unwrap();
    let _ = driver
        .run(
            ritsu::time::Monotonic::new(),
            CancellationToken::new(),
            ServeConfig::default(),
            Arc::new(|_: Endpoint| async { Err(()) }),
        )
        .await;
}

const WINDOW: i64 = 65_535;
/// Bytes at the start of a reply that tell which handler wrote it.
const TAG: usize = 8;
/// Reads and writes of a few bytes in one connection. Each costs the driver a turn over its
/// streams. This cuts at least four pages, while replies to a hundred requests in writes of
/// seven bytes took 290,000 turns and, with instrumentation, longer than an input may.
const SHORT: usize = 10_000;

struct Time(Clock);
impl Millis for Time {
    fn ticks(&self) -> u64 {
        self.0.now()
    }
    fn until(&self, due: u64) -> impl Future + Send {
        self.0.sleep_until(due)
    }
}

/// Splits one direction into frames. Shares no code with the codec.
#[derive(Default)]
struct Frames {
    /// Bytes before the first frame.
    skip: usize,
    bytes: VecDeque<u8>,
    end: usize,
}
struct Seen {
    kind: u8,
    flags: u8,
    id: u32,
    data: Vec<u8>,
    /// Bytes of this direction up to the end of the frame.
    end: usize,
}
fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}
impl Frames {
    fn push(&mut self, bytes: &[u8]) {
        let n = self.skip.min(bytes.len());
        self.skip -= n;
        self.bytes.extend(&bytes[n..]);
    }
    fn next(&mut self) -> Option<Seen> {
        let head: Vec<u8> = self.bytes.iter().take(9).copied().collect();
        if head.len() < 9 {
            return None;
        }
        let len = (word(&head) >> 8) as usize;
        if self.bytes.len() < 9 + len {
            return None;
        }
        self.end += 9 + len;
        Some(Seen {
            kind: head[3],
            flags: head[4],
            id: word(&head[5..]) & 0x7fff_ffff,
            data: self.bytes.drain(..9 + len).skip(9).collect(),
            end: self.end,
        })
    }
}

/// One stream as the peer sees it.
#[derive(Default)]
struct Stream {
    upload: Vec<u8>,
    uploaded: bool,
    /// Credit for uploads that the server has not taken back.
    room: i64,
    /// Credit for downloads beyond the initial window.
    credit: i64,
    head: bool,
    body: Vec<u8>,
    /// Where the frame with END_STREAM ends.
    ended: Option<usize>,
    reset: bool,
    /// The peer itself sent RST_STREAM.
    gone: bool,
}

/// What a run reached, so that a test notices if it no longer does.
#[derive(Default, Debug)]
pub struct Reached(pub BTreeMap<&'static str, usize>);
impl Reached {
    fn count(&mut self, what: &'static str) -> usize {
        let n = self.0.entry(what).or_default();
        *n += 1;
        *n
    }
}

#[derive(Default)]
struct World {
    input: VecDeque<u8>,
    /// Most bytes of the next read and write. Zero blocks.
    read: usize,
    write: usize,
    flush: bool,
    eof: bool,
    fail_read: bool,
    fail_write: bool,
    /// Transfers so far that a small `read` or `write` cut.
    short: usize,
    /// The server writes no more. It may still wait for the peer to leave.
    closed: bool,
    wakers: [Option<Waker>; 2],
    received: Frames,
    sent: Frames,
    written: usize,
    flushed: usize,

    streams: BTreeMap<u32, Stream>,
    highest: u32,
    /// Initial windows in the order of the SETTINGS that the server has read.
    initial: Vec<i64>,
    acked: usize,
    credit: i64,
    room: i64,
    pings: VecDeque<Vec<u8>>,
    /// The server has sent the PING that times its notice to leave.
    asked: bool,
    last: Option<u32>,
    over: bool,

    live: usize,
    /// Changes with every byte, flush and step of a handler.
    progress: usize,
    reached: Reached,
    /// The driver contains the panics of a handler, so it reports here.
    fault: Option<String>,
}

impl World {
    /// Count a transfer that `most` has cut. Whether that direction must be fast again.
    fn tired(&mut self, n: usize, most: usize) -> bool {
        self.short += usize::from(n == most && n < 1000);
        self.short >= SHORT
    }

    /// Bytes that the server has taken.
    fn arrived(&mut self, bytes: &[u8]) {
        self.received.push(bytes);
        while let Some(f) = self.received.next() {
            self.highest = self.highest.max(f.id);
            let ends = f.flags & 1 != 0;
            match f.kind {
                0 => {
                    self.room -= f.data.len() as i64;
                    let Some(s) = self.streams.get_mut(&f.id) else {
                        continue;
                    };
                    s.room -= f.data.len() as i64;
                    let mut data = &f.data[..];
                    if f.flags & 8 != 0 {
                        let pad = usize::from(data.first().copied().unwrap_or(0));
                        data = data.get(1..data.len().saturating_sub(pad)).unwrap_or(&[]);
                    }
                    if !s.uploaded {
                        s.upload.extend(data);
                        s.uploaded = ends;
                    }
                }
                1 => {
                    let s = self.streams.entry(f.id).or_insert_with(|| Stream {
                        room: WINDOW,
                        ..Stream::default()
                    });
                    s.uploaded |= ends;
                }
                3 if f.data.len() == 4 => {
                    if let Some(s) = self.streams.get_mut(&f.id) {
                        s.gone = true;
                        self.reached.count("peer reset");
                    }
                }
                4 if !ends => {
                    let mut initial = *self.initial.last().unwrap();
                    for entry in f
                        .data
                        .as_chunks::<6>()
                        .0
                        .iter()
                        .filter(|e| e[..2] == [0, 4])
                    {
                        initial = word(&entry[2..]).into();
                    }
                    self.initial.push(initial);
                }
                6 if !ends => self.pings.push_back(f.data),
                8 if f.data.len() == 4 => {
                    let n = i64::from(word(&f.data) & 0x7fff_ffff);
                    if f.id == 0 {
                        self.credit += n;
                    } else if let Some(s) = self.streams.get_mut(&f.id) {
                        s.credit += n;
                    }
                }
                _ => (),
            }
        }
    }

    /// Bytes that the server has written. Everything here must be legal.
    fn left(&mut self, bytes: &[u8]) {
        self.written += bytes.len();
        self.sent.push(bytes);
        while let Some(f) = self.sent.next() {
            assert!(!self.over, "a frame after the last GOAWAY");
            assert!(f.data.len() <= PAGE);
            let ends = f.flags & 1 != 0;
            if f.end == 9 + f.data.len() {
                assert_eq!((f.kind, f.flags, f.id), (4, 0, 0), "no preface");
                continue;
            }
            match f.kind {
                0 | 1 => {
                    let s = self.streams.get_mut(&f.id).expect("an idle stream");
                    assert!(s.ended.is_none() && !s.reset, "a closed stream");
                    if f.kind == 0 {
                        assert!(s.head, "DATA before the head");
                        s.body.extend(&f.data);
                        // Nobody knows before the ACK whether a new value was used.
                        let initial = self.initial[self.acked..].iter().max().unwrap();
                        // An empty frame may end a stream whose window a new value has made
                        // negative, see RFC 9113 sections 6.9.1 and 6.9.2.
                        let fits = s.body.len() as i64 <= initial + s.credit;
                        assert!(fits || ends && f.data.is_empty(), "stream window");
                        self.credit -= f.data.len() as i64;
                        assert!(self.credit >= 0, "connection window");
                    } else {
                        assert_ne!(f.flags & 4, 0, "a split field block");
                        if f.data.starts_with(b"\x08\x031") {
                            assert!(!s.head && !ends);
                            self.reached.count("interim");
                        } else if s.head {
                            assert!(ends, "trailers without an end");
                            self.reached.count("trailers");
                        } else {
                            assert!(self.last.is_none_or(|last| f.id <= last));
                            s.head = true;
                        }
                    }
                    if ends {
                        s.ended = Some(f.end);
                    }
                }
                3 => {
                    assert!(f.data.len() == 4 && f.id != 0 && f.id <= self.highest);
                    if let Some(s) = self.streams.get_mut(&f.id) {
                        s.reset = true;
                    }
                    self.reached.count("resets");
                    if word(&f.data) == 7 {
                        self.reached.count("refusals");
                    }
                }
                4 => {
                    assert!(ends && f.data.is_empty() && f.id == 0);
                    self.acked += 1;
                    assert!(self.acked < self.initial.len(), "an ACK for nothing");
                }
                6 if !ends => {
                    // Once, behind a notice that refuses nothing.
                    assert_eq!(f.data, b"ritsuage");
                    assert!(!self.asked && self.last == Some(0x7fff_ffff));
                    self.asked = true;
                    self.reached.count("retired");
                }
                6 => assert_eq!((ends, Some(f.data)), (true, self.pings.pop_front())),
                7 => {
                    let last = word(&f.data);
                    assert!(self.last.is_none_or(|before| last <= before));
                    if self.asked && self.last == Some(0x7fff_ffff) && last < 0x7fff_ffff {
                        self.reached.count("cut by age");
                    }
                    self.last = Some(last);
                    self.over = word(&f.data[4..]) != 0;
                    if self.over {
                        self.reached.count("errors");
                    }
                }
                8 => {
                    let n = i64::from(word(&f.data));
                    assert!(n > 0);
                    if f.id == 0 {
                        self.room += n;
                        assert!(self.room <= 100 * 65535);
                    } else {
                        let s = self.streams.get_mut(&f.id).expect("an idle stream");
                        assert!(!s.reset, "credit for a closed stream");
                        s.room += n;
                        assert!(s.room <= WINDOW);
                    }
                }
                kind => panic!("unexpected frame {kind}"),
            }
        }
    }

    /// A handler was told that its reply is complete.
    fn confirm(&mut self, body: &[u8], echo: bool, wire: bool) -> Result<(), String> {
        self.reached.count("confirmed");
        let done = |s: &Stream| s.ended.is_some_and(|end| end <= self.flushed);
        if self.streams.values().filter(|s| done(s)).count() < self.reached.0["confirmed"] {
            return Err("more replies confirmed than flushed".into());
        }
        if !wire {
            return Ok(());
        }
        let tagged = |s: &&Stream| s.body.get(..TAG) == Some(&body[..TAG]);
        let Some(s) = self.streams.values().find(tagged) else {
            return Err("a confirmed reply is not in the output".into());
        };
        if !done(s) || s.body != body {
            return Err("a confirmed reply is incomplete".into());
        }
        if echo {
            self.reached.count("echoed");
            if !s.uploaded || s.upload != body[TAG..] {
                return Err("another body than the peer sent".into());
            }
        }
        Ok(())
    }

    /// Once all output is written, requests beyond 100 open streams are refused.
    fn check_open(&mut self) {
        if self.closed || self.fail_write || self.write == 0 || !self.flush {
            return;
        }
        let known = |id: u32| self.last.is_none_or(|last| id <= last);
        let open = |s: &Stream| !s.reset && !s.gone && !(s.uploaded && s.ended.is_some());
        let n = self.streams.iter().filter(|(id, s)| known(**id) && open(s));
        let n = n.count();
        assert!(n <= 100, "{n} open streams");
        if n == 100 {
            self.reached.count("full");
        }
    }

    fn wake(&mut self) {
        self.wakers
            .iter_mut()
            .filter_map(Option::take)
            .for_each(Waker::wake);
    }
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<World>>);
impl Shared {
    /// A failed check poisons the lock. Destructors still need it.
    fn lock(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}
impl PollRead for Shared {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let w = &mut *self.lock();
        let n = w.read.min(dst.len()).min(w.input.len());
        if n == 0 {
            if w.fail_read {
                w.reached.count("peer gone");
                return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()));
            }
            if w.eof && w.input.is_empty() {
                return Poll::Ready(Ok(0));
            }
            w.wakers[0] = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if w.tired(n, w.read) {
            w.read = PAGE;
        }
        let bytes: Vec<u8> = w.input.drain(..n).collect();
        dst[..n].copy_from_slice(&bytes);
        w.progress += 1;
        w.arrived(&bytes);
        Poll::Ready(Ok(n))
    }
}
impl PollWrite for Shared {
    fn poll_write(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let w = &mut *self.lock();
        assert!(!w.closed, "output after the end");
        if w.fail_write {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        if w.write == 0 {
            w.reached.count("blocked");
            w.wakers[1] = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let n = w.write.min(src.len());
        if w.tired(n, w.write) {
            w.write = PAGE + 9;
        }
        w.progress += 1;
        w.left(&src[..n]);
        Poll::Ready(Ok(n))
    }
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        parts: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        // Copying two whole pages for each short write made a small input take seconds.
        let most = self.lock().write;
        let bytes = parts.iter().flat_map(|p| p.iter().copied());
        let bytes: Vec<u8> = bytes.take(most).collect();
        self.poll_write(state, cx, &bytes)
    }
    fn poll_flush(&mut self, _: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let w = &mut *self.lock();
        if !w.flush {
            w.reached.count("late");
            w.wakers[1] = Some(cx.waker().clone());
            return Poll::Pending;
        }
        w.progress += usize::from(w.flushed != w.written);
        w.flushed = w.written;
        Poll::Ready(Ok(()))
    }
    fn poll_close_write(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.lock().closed = true;
        Poll::Ready(Ok(()))
    }
}

struct Running(Shared);
impl Drop for Running {
    fn drop(&mut self) {
        let w = &mut *self.0.lock();
        w.live -= 1;
        w.progress += 1;
    }
}

/// The second byte of the target selects what a handler does, the third a size.
async fn handle(mut x: Endpoint, world: Shared, gate: CancellationToken) -> Result<(), ()> {
    let number = {
        let w = &mut *world.lock();
        w.live += 1;
        w.progress += 1;
        w.reached.count("handlers")
    };
    let _running = Running(world.clone());
    let target = x.request.target().as_bytes();
    let choice = |i: usize| target.get(i).copied().unwrap_or(0) % 32;
    let (kind, size) = (choice(1), usize::from(choice(2)) * 5000);
    let wire = x.request.method != Method::Head;
    let mut body = format!("{number:0TAG$x}").into_bytes();
    match kind {
        1 if size % 10000 == 0 => loop {
            let chunk = x.read_chunk().await?;
            if chunk.is_empty() {
                break;
            }
            body.extend(chunk);
            world.lock().progress += 1;
        },
        1 => {
            let mut piece = [0; 31];
            loop {
                let n = x.read(&mut piece).await?;
                if n == 0 {
                    break;
                }
                body.extend(&piece[..n]);
                world.lock().progress += 1;
                yield_now().await;
            }
        }
        2 => return Ok(()),
        3 => return Err(()),
        4 => {
            world.lock().reached.count("held");
            pending().await
        }
        5 => drop(x.read(&mut [0; 100]).await?),
        6 => gate.cancelled().await,
        _ => (),
    }
    if kind != 1 {
        body.resize(TAG + size, number as u8);
    }
    let mut trailers = Headers::new();
    if matches!(kind, 1 | 7) && wire {
        trailers.append("x-end", "yes").unwrap();
    }
    if kind < 7 {
        x.respond(Response::new(Status::OK).body(body.clone()), trailers)
            .await?;
    } else {
        x.send(true, false, b"\x08\x03100").await?;
        x.started = true;
        let head = block(Some((Status::OK, None)), &Headers::new())?;
        x.send(true, false, &head).await?;
        if kind == 8 {
            // A write that is dropped while it waits must not be confirmed later.
            for _ in 0..3 {
                let piece = Piece::Keep(Cow::Owned(vec![1; PAGE]));
                let mut write = pin!(x.body(piece, false));
                poll_fn(|cx| Poll::Ready(write.as_mut().poll(cx).is_ready())).await;
            }
            return Ok(());
        }
        for piece in body.chunks(5000).filter(|_| wire) {
            x.body(Piece::Copy(piece), false).await?;
            world.lock().progress += 1;
            yield_now().await;
        }
        if trailers.is_empty() {
            x.send(false, true, &[]).await?;
        } else {
            x.send(true, true, &block(None, &trailers)?).await?;
        }
    }
    let w = &mut *world.lock();
    if let Err(fault) = w.confirm(&body, kind == 1, wire) {
        w.fault.get_or_insert(fault);
    }
    Ok(())
}

fn frame(out: &mut VecDeque<u8>, kind: u8, flags: u8, id: u32, data: &[u8]) {
    out.extend(&(data.len() as u32).to_be_bytes()[1..]);
    out.extend([kind, flags]);
    out.extend(id.to_be_bytes());
    out.extend(data);
}

/// The input of the fuzzer. It ends in zeros.
struct Script<'a>(&'a [u8]);
impl Script<'_> {
    fn byte(&mut self) -> u8 {
        let Some((&first, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        first
    }
    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[usize::from(self.byte()) % from.len()]
    }
    fn take(&mut self, most: u8) -> Vec<u8> {
        let n = usize::from(self.byte() % most);
        (0..n.min(self.0.len())).map(|_| self.byte()).collect()
    }
    fn request(&mut self, out: &mut VecDeque<u8>, id: u32) {
        let (kind, shape) = (self.byte() % 10, self.byte());
        let methods: [&[u8]; 4] = [b"\x82", b"\x83", b"\x02\x04HEAD", b"\x02\x07CONNECT"];
        let method = usize::from(shape / 2 % 8);
        let mut fields = methods[if method < 6 { method / 3 } else { method - 4 }].to_vec();
        if method != 7 {
            fields.extend(b"\x86\x04\x03/");
            fields.extend([b'`' + kind, b'`' + shape / 16]);
        }
        fields.extend(b"\x01\x01x");
        frame(out, 1, 4 | shape & 1, id, &fields);
    }
}

struct Flag(AtomicBool);
impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, SeqCst);
    }
}

async fn session(data: Vec<u8>, spawner: ritsu::runtime::Spawner) -> Reached {
    let world = Shared::default();
    {
        let w = &mut *world.lock();
        (w.read, w.write, w.flush) = (PAGE, PAGE + 9, true);
        w.initial.push(WINDOW);
        (w.credit, w.room) = (WINDOW, WINDOW);
        w.input.extend(PREFACE);
        frame(&mut w.input, 4, 0, 0, &[]);
        w.received.skip = PREFACE.len();
    }
    // Some inputs get a budget that a few uploads exhaust.
    let budget = [512 * MIB, BASE + 2 * HEAD][usize::from(data.len() % 5 == 0)];
    let server = Arc::new(Server(AtomicUsize::new(0), budget));
    let driver = Driver::new(world.clone(), spawner, server.clone(), 1).unwrap();
    let budget = driver.budget.clone();
    let clock = Clock::default();
    let (stop, gate) = (CancellationToken::new(), CancellationToken::new());
    let handler = {
        let (world, gate) = (world.clone(), gate.clone());
        move |x| handle(x, world.clone(), gate.clone())
    };
    // Some connections grow old during the script.
    let mut config = ServeConfig::default();
    if data.len() % 3 == 0 {
        config.connection.max_connection_age = std::time::Duration::from_secs(5);
    }
    let run = driver.run(Time(clock.clone()), stop.clone(), config, Arc::new(handler));
    let mut run = Some(Box::pin(run));
    let flag = Arc::new(Flag(AtomicBool::new(true)));
    let waker = Waker::from(flag.clone());
    let mut script = Script(&data);
    let mut next = 1u32;
    let mut rounds = 0;
    let mut fresh = true;
    while let Some(connection) = &mut run {
        let more = !script.0.is_empty();
        if std::mem::take(&mut fresh) {
            // The peer cannot acknowledge SETTINGS that it has not seen.
        } else if more {
            let op = script.byte();
            let w = &mut *world.lock();
            let recent = |v: u8| next.saturating_sub(2 + 2 * u32::from(v % 16)).max(1);
            let end = op >> 4 & 1;
            match op % 16 {
                0 | 1 => {
                    script.request(&mut w.input, next);
                    next += 2;
                }
                2 => {
                    let (id, n) = (recent(script.byte()), usize::from(script.byte()));
                    let data = vec![id as u8; 1 + n * n / 4];
                    // The first byte is also a valid length of the padding.
                    frame(&mut w.input, 0, end | (op >> 5 & 1) << 3, id, &data);
                }
                3 => frame(
                    &mut w.input,
                    1,
                    4 | end,
                    recent(script.byte()),
                    b"\0\x01x\x01y",
                ),
                4 => frame(&mut w.input, 3, 0, recent(script.byte()), &[0, 0, 0, 8]),
                5 => {
                    let id = [0, recent(script.byte())][usize::from(end)];
                    let n: u32 = script.pick(&[1, 5, 1000, 16384, 65535, 1 << 20, 1 << 30, 0]);
                    frame(&mut w.input, 8, 0, id, &n.to_be_bytes());
                }
                6 if end == 1 => frame(&mut w.input, 4, 1, 0, &[]),
                6 => {
                    let n: u32 = script.pick(&[0, 1, 5, 1000, 65535, 1 << 20, i32::MAX as u32]);
                    let entry = [&[0, 4][..], &n.to_be_bytes()].concat();
                    frame(&mut w.input, 4, 0, 0, &entry);
                }
                7 if end == 1 => frame(&mut w.input, 6, 1, 0, b"ritsuage"),
                7 => frame(&mut w.input, 6, 0, 0, &[script.byte(); 8]),
                8 => w.input.extend(script.take(32)),
                9 => {
                    let (kind, flags) = (script.byte() % 12, script.byte());
                    let id = recent(script.byte()) * u32::from(end);
                    let data = script.take(16);
                    frame(&mut w.input, kind, flags, id, &data);
                }
                10 => w.read = script.pick(&[0, 1, 9, 13, 100, PAGE]),
                11 => {
                    w.write = script.pick(&[0, 7, 9, 13, 1000, PAGE + 9]);
                    w.flush = end == 0;
                }
                12 => clock.advance(script.pick(&[1, 100, 1000, 5000, 10000, 30000])),
                13 => drop(gate.cancel()),
                14 => {
                    for _ in 0..script.byte() % 128 {
                        let mut same = Script(script.0);
                        same.request(&mut w.input, next);
                        next += 2;
                    }
                    script.take(1);
                }
                _ => match script.byte() % 8 {
                    0 => w.fail_read = true,
                    1 => w.fail_write = true,
                    2 => w.eof = true,
                    3 => {
                        if w.write == 0 && w.reached.0.contains_key("blocked") {
                            w.reached.count("shutdown blocked");
                        }
                        stop.cancel();
                    }
                    _ => (),
                },
            }
            w.wake();
            if op & 64 != 0 {
                continue;
            }
        } else {
            if rounds == 0 {
                // Let go of the peer, then end in one of three ways.
                {
                    let w = &mut *world.lock();
                    (w.read, w.write, w.flush) = (PAGE, PAGE + 9, true);
                    w.eof |= data.len() % 3 == 1;
                    w.wake();
                }
                match data.len() % 3 {
                    0 => run = None,
                    1 => (),
                    _ => drop(stop.cancel()),
                }
                rounds += 1;
                continue;
            }
            // Every wait has a limit, so the connection ends even if nothing else happens.
            rounds += 1;
            assert!(rounds < 200, "the connection does not end");
            clock.advance(500);
        }
        // Poll as an executor would, only after a wake, and let the handlers run in between.
        let (mut quiet, mut idle, mut before) = (0, 0, 0);
        while quiet < 3 {
            if !flag.0.swap(false, SeqCst) {
                quiet += 1;
                yield_now().await;
                continue;
            }
            quiet = 0;
            let result = connection.as_mut().poll(&mut Context::from_waker(&waker));
            assert!(budget.output.load(SeqCst) <= MIB && budget.used.load(SeqCst) <= 16 * MIB);
            {
                let w = &mut *world.lock();
                w.reached.count("polls");
                assert!(w.live <= 127, "{} handlers", w.live);
                idle = if w.progress == before { idle + 1 } else { 0 };
                before = w.progress;
                // One page can hold this many field blocks, and a turn decodes two of them.
                assert!(idle < 100 + PAGE / 18, "busy without progress");
                if let Poll::Ready((result, left)) = result {
                    assert_eq!(left, 0, "handlers outlive the connection");
                    let torn: Vec<u8> = w.sent.bytes.iter().copied().collect();
                    // A client that leaves without an open request is no error.
                    let left = w.eof || w.fail_read || w.fail_write;
                    // After the idle limit, the last GOAWAY gets a single write.
                    let head = [0, 0, 8, 7, 0, 0, 0, 0, 0];
                    let notice = head.starts_with(&torn[..torn.len().min(9)]);
                    assert!(result.is_err() || left || notice, "a torn frame");
                    // A failure may cut a frame short, but nothing goes into its place.
                    let end = torn.get(torn.len().saturating_sub(17)..);
                    let inside = end.is_some_and(|e| e.starts_with(&head));
                    assert!(torn.len() <= 17 || !inside, "GOAWAY inside a frame");
                }
            }
            if result.is_ready() {
                run = None;
                break;
            }
            yield_now().await;
        }
        if run.is_some() {
            world.lock().check_open();
        }
        if let Some(fault) = &world.lock().fault {
            panic!("{fault}");
        }
    }
    drop(run);
    for _ in 0..1000 {
        if budget.used.load(SeqCst) == BASE && world.lock().live == 0 {
            break;
        }
        yield_now().await;
    }
    assert_eq!(world.lock().live, 0);
    assert_eq!(budget.output.load(SeqCst), 0);
    assert_eq!(budget.used.load(SeqCst), BASE);
    drop(budget);
    assert_eq!(server.0.load(SeqCst), 0);
    if let Some(fault) = &world.lock().fault {
        panic!("{fault}");
    }
    let reached = std::mem::take(&mut world.lock().reached);
    reached
}

/// The single worker shared by all scripted connections.
pub fn runtime() -> &'static Runtime {
    // One worker, so that the same input gives the same schedule.
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime::new(1, 256).unwrap())
}

/// Run one script through connection teardown and handler cleanup.
pub fn exercise(data: &[u8]) -> Reached {
    if data.len() > 4096 {
        return Reached::default();
    }
    let rt = runtime();
    let session = rt.spawn(session(data.to_vec(), rt.spawner())).unwrap();
    rt.block_on(session).unwrap()
}
