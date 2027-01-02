use super::{cx, driver::Driver, mail::*, Error, Socket, FULL, PAGE};
use crate::{Response, ServeConfig};
use ritsu::{sim::Clock, sync::CancellationToken, Runtime};
use ritsu_http_proto::{Headers, Status};
use std::{
    future::{pending, Future},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

const GET: &[u8] = b"\x82\x86\x84\x01\x01x";

fn test_runtime(capacity: usize) -> Runtime {
    let mut builder = Runtime::builder().workers(1).capacity(capacity);
    if cfg!(miri) {
        // The in-memory socket needs neither kqueue nor timerfd.
        builder = builder.io_driver(ritsu::io::IoDriver::ReactorThread);
    }
    builder.build().unwrap()
}

fn setup() -> (Runtime, Driver<Socket>) {
    let rt = test_runtime(256);
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    let d = Driver::new(io, rt.spawner(), Arc::default(), 1).unwrap();
    (rt, d)
}
async fn hang(_x: Endpoint) -> Result<(), ()> {
    pending().await
}
fn pump<H, F>(d: &mut Driver<Socket>, h: &Arc<H>, mut done: impl FnMut(&mut Driver<Socket>) -> bool)
where
    H: Fn(Endpoint) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), ()>> + Send + 'static,
{
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        d.turn(&mut cx(), 0, h).unwrap();
        if done(d) {
            return;
        }
        assert!(Instant::now() < limit, "driver stalled");
        std::thread::yield_now();
    }
}

#[test]
fn configured_header_deadline_caps_a_fragmented_field_block() {
    for (finish_at, expected) in [(24, Ok(())), (25, Err(FULL))] {
        let (_rt, mut d) = setup();
        let mut config = ServeConfig::default();
        config.connection.header_timeout = Duration::from_millis(25);
        d.configure(&config.connection);
        let h = Arc::new(hang);
        // One valid request, split between HEADERS and CONTINUATION.
        d.wire.io.frame(1, 1, 1, &GET[..3]);
        d.turn(&mut cx(), 0, &h).unwrap();
        d.wire.io.frame(9, 4, 1, &GET[3..]);
        assert_eq!(d.turn(&mut cx(), finish_at, &h).map(drop), expected);
        assert_eq!(d.tasks.len(), usize::from(expected.is_ok()));
    }
}

#[test]
fn connect_releases_its_head_after_the_501_flushes_without_a_child() {
    let (_rt, mut d) = setup();
    let base = d.budget.used.load(Relaxed);
    d.wire.io.frame(1, 5, 1, b"\x02\x07CONNECT\x01\x05x:443");
    let h = Arc::new(hang);
    for _ in 0..2 {
        d.turn(&mut cx(), 0, &h).unwrap();
    }
    assert!(d.tasks.is_empty());
    assert!(d.wire.io.frames().contains(&(1, 5, 1, &b"\x08\x03501"[..])));
    assert_eq!(d.budget.used.load(Relaxed), base);
}

#[test]
fn handed_off_endpoint_keeps_its_receipt_after_handler_join() {
    let (rt, mut d) = setup();
    d.wire.io.frame(1, 5, 1, GET);
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    let mut x = rx.try_recv().unwrap();
    let mut response = std::pin::pin!(x.respond(Response::new(Status::OK), Headers::new()));
    assert!(response.as_mut().poll(&mut cx()).is_pending());
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(
        response.as_mut().poll(&mut cx()),
        std::task::Poll::Ready(Ok(()))
    );
}

#[path = "pipeline.rs"]
mod pipeline;

#[test]
fn receipt_trace_matches_flushed_prefix() {
    use std::task::Poll;

    // END_STREAM | END_HEADERS, stream 1, static HPACK index 9 (:status 204).
    const FRAME: &[u8] = &[0, 0, 1, 1, 5, 0, 0, 0, 1, 0x89];
    let (rt, mut d) = setup();
    d.wire.io.frame(1, 5, 1, GET);
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    let base = d.wire.io.out.len();
    assert_eq!(d.wire.io.flushed_bytes, base);
    let x = rx.try_recv().unwrap();
    let mut response = std::pin::pin!(x.send(true, true, b"\x89"));
    assert!(response.as_mut().poll(&mut cx()).is_pending());

    let mut trace = Vec::new();
    let turns = [
        (0, true),
        (3, true),
        (0, true),
        (7, false),
        (0, false),
        (0, true),
    ];
    for (write, flush) in turns {
        d.wire.io.write = write;
        d.wire.io.flush = flush;
        d.turn(&mut cx(), 0, &h).unwrap();
        let io = &d.wire.io;
        let receipt = response.as_mut().poll(&mut cx());
        trace.push((io.out.len() - base, io.flushed_bytes - base, receipt));
        if receipt.is_ready() {
            break;
        }
    }
    // One outstanding frame, a greedy socket and one short write per turn.
    // Predict the receipt from transport inputs, not the driver's sequence numbers.
    let (mut sent, mut committed) = (0, 0);
    let expected = turns.map(|(write, flush)| {
        sent = (sent + write).min(FRAME.len());
        if flush {
            committed = sent;
        }
        let receipt = if committed == FRAME.len() {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        };
        (sent, committed, receipt)
    });
    eprintln!("(written, flushed, response) = {trace:?}");
    assert_eq!(&d.wire.io.out[base..], FRAME);
    assert_eq!(trace, expected);
    for i in [1, 3] {
        let mut early = trace.clone();
        early[i].2 = Poll::Ready(Ok(()));
        assert_ne!(early, expected);
    }
}

#[test]
fn d2_reset_in_same_read_even_across_a_turn() {
    let (_rt, mut d) = setup();
    let h = Arc::new(hang);
    for id in [1, 3, 5] {
        d.wire.io.frame(1, 4, id, GET);
    }
    for id in [1, 3] {
        d.wire.io.frame(3, 0, id, &[0; 4]);
    }
    d.wire.io.frame(8, 0, 5, &[0; 4]);
    assert!(d.turn(&mut cx(), 0, &h).unwrap());
    assert!(d.tasks.is_empty());
    d.turn(&mut cx(), 0, &h).unwrap();
    assert!(d.tasks.is_empty());
    assert!(d.wire.io.frames().iter().any(|f| f.0 == 3 && f.2 == 5));
}

#[test]
fn d11_validate_before_commit_and_keep_trailers_separate() {
    let (_rt, mut d) = setup();
    let checked = Arc::new(AtomicUsize::new(0));
    let count = checked.clone();
    let h = Arc::new(move |mut x: Endpoint| {
        let count = count.clone();
        async move {
            let mut b = [0; 4];
            assert_eq!(x.read(&mut b).await?, 4);
            assert_eq!(&b, b"body");
            assert_eq!(x.read(&mut b).await?, 0);
            assert!(!x.request.headers().contains("x"));
            assert_eq!(x.trailers().unwrap().get_str("x"), Some("y"));
            assert!(Response::new(Status::OK).header("x", "a\r\nb").is_err());
            for name in ["connection", "Upgrade", "content-length", "te"] {
                assert!(x
                    .respond(
                        Response::new(Status::OK).header(name, "1").unwrap(),
                        Headers::new()
                    )
                    .await
                    .is_err());
            }
            assert!(x
                .respond(
                    Response::new(Status::OK),
                    Headers::from_pairs([("cookie", "a")]).unwrap()
                )
                .await
                .is_err());
            x.respond(
                Response::new(Status::OK).body(b),
                Headers::from_pairs([("x", "yes")]).unwrap(),
            )
            .await?;
            count.fetch_add(1, Relaxed);
            Ok(())
        }
    });
    d.wire.io.read = 1;
    d.wire.io.write = 1;
    d.wire.io.frame(1, 4, 1, GET);
    d.wire.io.frame(0, 0, 1, b"body");
    // Empty DATA without END_STREAM must leave the reader waiting for trailers.
    d.wire.io.frame(0, 0, 1, b"");
    d.wire.io.frame(1, 5, 1, b"\x00\x01x\x01y");
    pump(&mut d, &h, |_| checked.load(Relaxed) == 1);
    let frames: Vec<_> = d
        .wire
        .io
        .frames()
        .into_iter()
        .filter(|f| f.2 == 1 && f.0 != 8)
        .collect();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[1], (0, 0, 1, &b"body"[..]));
    assert_eq!(frames[2].1, 5);
}

#[test]
fn connection_task_wakes_for_mail_and_drains_after_the_last_receipt() {
    let (rt, mut d) = setup();
    d.wire.io.read = 3;
    d.wire.io.write = 2;
    d.wire.io.frame(1, 4, 1, GET);
    d.wire.io.frame(0, 1, 1, b"z");
    let stop = CancellationToken::new();
    let finished = stop.clone();
    let h = Arc::new(move |mut x: Endpoint| {
        let finished = finished.clone();
        async move {
            let mut b = [0];
            assert_eq!(x.read(&mut b).await?, 1);
            assert_eq!(b, [b'z']);
            reply(x).await?;
            finished.cancel();
            Ok(())
        }
    });
    let task = rt
        .spawn(d.run(Clock::default(), stop, ServeConfig::default(), h))
        .unwrap();
    let result = rt
        .block_on(ritsu::time::timeout(Duration::from_secs(5), task))
        .unwrap()
        .unwrap();
    assert_eq!(result, (Ok(()), 0));
}

#[test]
fn shutdown_stops_admission_and_joins() {
    let (rt, d) = setup();
    let stop = CancellationToken::new();
    stop.cancel();
    let server = d.budget.clone();
    let run = d.run(
        Clock::default(),
        stop,
        ServeConfig::default(),
        Arc::new(hang),
    );
    let result = rt
        .block_on(ritsu::time::timeout(Duration::from_secs(5), run))
        .unwrap();
    assert_eq!(result, (Ok(()), 0));
    assert_eq!(server.output.load(Relaxed), 0);
}

#[test]
fn shutdown_with_every_response_slot_full_aborts_and_reaps_at_grace() {
    let (rt, mut d) = setup();
    let h = Arc::new(reply);
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 0, 0, 0]);
    for i in 0..100 {
        d.wire.io.frame(1, 5, 2 * i + 1, GET);
    }
    pump(&mut d, &h, |d| d.queued_data() == 100 * CHUNK);
    assert_eq!(d.tasks.len(), 100);
    // Isolate grace from the 10 s SETTINGS receipt timeout.
    d.wire.io.frame(4, 1, 0, &[]);
    let budget = d.budget.clone();
    let stop = CancellationToken::new();
    stop.cancel();
    let clock = Clock::default();
    let mut run = std::pin::pin!(d.run(clock.clone(), stop, ServeConfig::default(), h));
    assert!(run.as_mut().poll(&mut cx()).is_pending());
    clock.advance(29999);
    assert!(run.as_mut().poll(&mut cx()).is_pending());
    assert_eq!(budget.output.load(Relaxed), 100 * CHUNK);
    clock.advance(1);
    let result = rt
        .block_on(ritsu::time::timeout(Duration::from_secs(6), run))
        .unwrap();
    assert_eq!(result, (Err(Error::Cancel), 0));
    assert_eq!(budget.output.load(Relaxed), 0);
}

#[test]
fn panic_before_response_gets_500_and_sibling_completes() {
    let (rt, mut d) = setup();
    let h = Arc::new(|x: Endpoint| async move {
        if x.request.target() == "/" {
            panic!("handler failed")
        }
        ok(x).await
    });
    d.wire.io.frame(1, 5, 1, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    d.wire.io.frame(1, 5, 3, b"\x82\x86\x85\x01\x01x");
    pump(&mut d, &h, |d| {
        d.wire.io.frames().iter().filter(|f| f.0 == 1).count() == 2
    });
    assert!(d.wire.io.frames().contains(&(1, 5, 1, &[0x8e][..])));
    assert!(d
        .wire
        .io
        .frames()
        .iter()
        .any(|f| f.2 == 3 && f.3.first() == Some(&0x88)));
    join(&rt, &mut d);
}

#[test]
fn cancelled_read_preserves_bytes_and_cancelled_write_resets_only_its_stream() {
    let (rt, mut d) = setup();
    let ready = Arc::new(AtomicUsize::new(0));
    let started = ready.clone();
    let gate = Arc::new(ritsu::sync::Notify::new());
    let release = gate.clone();
    let (tx, cancelled) = std::sync::mpsc::channel();
    let h = Arc::new(move |mut x: Endpoint| {
        let started = started.clone();
        let release = release.clone();
        let tx = tx.clone();
        async move {
            if x.request.target() != "/" {
                return ok(x).await;
            }
            let mut b = [0; 1];
            assert!(crate::transport::now(|| x.read(&mut b)).await.is_none());
            started.store(1, Relaxed);
            assert_eq!(x.read(&mut b).await?, 1);
            assert_eq!(b, [42]);
            release.notified().await;
            assert!(crate::transport::now(
                || x.respond(Response::new(Status::OK).body(vec![1]), Headers::new())
            )
            .await
            .is_none());
            tx.send(()).unwrap();
            hang(x).await
        }
    });
    d.wire.io.frame(1, 4, 1, GET);
    pump(&mut d, &h, |_| ready.load(Relaxed) == 1);
    d.wire.io.frame(0, 1, 1, &[42]);
    d.wire.io.frame(1, 5, 3, b"\x82\x86\x85\x01\x01x");
    // Cancel before selection: after a terminal commit the stream can already be retired.
    d.turn(&mut cx(), 0, &h).unwrap();
    gate.notify_one();
    cancelled.recv_timeout(Duration::from_secs(5)).unwrap();
    pump(&mut d, &h, |d| {
        let frames = d.wire.io.frames();
        frames.contains(&(3, 0, 1, &[0, 0, 0, 8][..]))
            && frames.iter().any(|f| f.0 == 1 && f.2 == 3)
    });
    join(&rt, &mut d);
    join(&rt, &mut d);
    assert_eq!(d.budget.output.load(Relaxed), 0);
}

fn join(rt: &Runtime, d: &mut Driver<Socket>) {
    let (_, result) = rt
        .block_on(ritsu::time::timeout(
            Duration::from_secs(5),
            d.tasks.join_next(),
        ))
        .unwrap()
        .unwrap();
    if let Ok(k) = result {
        d.joined(k)
    }
}

#[test]
fn d1_cancel_both_ways_and_hold_permits_until_join() {
    struct End(Arc<AtomicUsize>);
    impl Drop for End {
        fn drop(&mut self) {
            self.0.fetch_add(1, Relaxed);
        }
    }
    let (rt, mut d) = setup();
    let starts = Arc::new(AtomicUsize::new(0));
    let ends = Arc::new(AtomicUsize::new(0));
    let (a, b) = (starts.clone(), ends.clone());
    let h = Arc::new(move |x: Endpoint| {
        let (a, b) = (a.clone(), b.clone());
        async move {
            let _end = End(b);
            a.fetch_add(1, Relaxed);
            hang(x).await
        }
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    for n in 0..127 {
        let id = 2 * n + 1;
        d.wire.io.frame(1, 4, id, GET);
        if n == 126 {
            // The last permit is still a pending request during this read.
            d.wire.io.frame(1, 4, 255, GET);
        }
        pump(&mut d, &h, |d| {
            assert_eq!(d.tasks.len(), n as usize + 1);
            starts.load(Relaxed) == n as usize + 1
        });
        d.wire.io.frame(if n < 64 { 3 } else { 8 }, 0, id, &[0; 4]);
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.tasks.len(), n as usize + 1);
    }
    assert!(d.wire.io.frames().contains(&(3, 0, 255, &[0, 0, 0, 7][..])));
    // Refill the reset allowance before testing the unjoined tasks alone.
    d.wire.io.frame(1, 4, 257, GET);
    d.turn(&mut cx(), 1000, &h).unwrap();
    assert_eq!(d.tasks.len(), 127);
    assert!(d.wire.io.frames().contains(&(3, 0, 257, &[0, 0, 0, 7][..])));
    for n in 1..=127 {
        join(&rt, &mut d);
        assert!(ends.load(Relaxed) >= n);
    }
    assert!(d.tasks.is_empty());
    assert_eq!(starts.load(Relaxed), 127);
}

pub(crate) fn full_head() -> Vec<u8> {
    head_of(65536)
}

/// A request head of this many decoded bytes, counting 32 for each field.
pub(crate) fn head_of(decoded: usize) -> Vec<u8> {
    use ritsu_http_proto::h2::hpack::{encode, Block, Field};
    let mut fields: Vec<_> = [
        (":method", "GET"),
        (":scheme", "http"),
        (":path", "/"),
        (":authority", "x"),
    ]
    .into_iter()
    .map(|(n, v)| Field {
        name: n.into(),
        value: v.into(),
        sensitive: false,
    })
    .collect();
    let mut left = decoded
        - fields
            .iter()
            .map(|f| f.name.len() + f.value.len() + 32)
            .sum::<usize>();
    while left > 0 {
        let size = left.min(8192);
        fields.push(Field {
            name: vec![b'x'],
            value: vec![b'y'; size - 33],
            sensitive: false,
        });
        left -= size;
    }
    encode(Block::Head, &fields).unwrap()
}

#[test]
fn d3_charge_one_hundred_streams_and_refuse_at_both_limits() {
    let rt = Runtime::new(1, 256).unwrap();
    let server = Arc::new(Server::default());
    let mut d = Driver::new(Socket::default(), rt.spawner(), server.clone(), 1).unwrap();
    let h = Arc::new(hang);
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 0, 0, 0]);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    let base = server.0.load(Relaxed);
    for i in 0..100 {
        d.wire.io.frame(1, 4, 2 * i + 1, GET);
        pump(&mut d, &h, |d| d.tasks.len() == i as usize + 1);
    }
    let used = d.budget.used.load(Relaxed);
    assert!(used >= base + 100 * 32 * 1024 && used <= 16 * MIB);
    assert_eq!(server.0.load(Relaxed), used);
    d.wire.io.frame(1, 4, 201, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    assert!(d.wire.io.frames().contains(&(3, 0, 201, &[0, 0, 0, 7][..])));
    d.wire.io.frame(3, 0, 1, &[0; 4]);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    assert!(server.0.load(Relaxed) < used);
    let hold = d
        .budget
        .reserve(16 * MIB - d.budget.used.load(Relaxed), false)
        .unwrap();
    assert!(d.budget.reserve(1, false).is_none());
    d.wire.io.frame(1, 4, 203, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    drop(hold);
    let others: Vec<_> = (0..32)
        .map(|_| {
            let b = Budget::new(server.clone()).unwrap();
            b.reserve(15 * MIB, false).unwrap()
        })
        .collect();
    let last = Budget::new(server.clone())
        .unwrap()
        .reserve(512 * MIB - server.0.load(Relaxed), false)
        .unwrap();
    assert_eq!(server.0.load(Relaxed), 512 * MIB);
    d.wire.io.frame(1, 4, 205, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    for id in [203, 205] {
        assert!(d.wire.io.frames().contains(&(3, 0, id, &[0, 0, 0, 7][..])));
    }
    drop((last, others, d, rt));
    assert_eq!(server.0.load(Relaxed), 0);
}

// A request head over as many frames as it needs, with the upload left open.
fn send_head(d: &mut Driver<Socket>, id: u32, block: &[u8]) {
    for (i, b) in block.chunks(PAGE).enumerate() {
        d.wire.io.frame(
            if i == 0 { 1 } else { 9 },
            if (i + 1) * PAGE >= block.len() { 4 } else { 0 },
            id,
            b,
        );
    }
}

fn refused<H, F>(d: &mut Driver<Socket>, h: &Arc<H>, id: u32)
where
    H: Fn(Endpoint) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), ()>> + Send + 'static,
{
    pump(d, h, |d| {
        d.wire.io.frames().contains(&(3, 0, id, &[0, 0, 0, 7][..]))
    });
}

#[test]
fn d15_open_request_heads_of_one_connection_stop_at_one_mib() {
    let rt = test_runtime(256);
    let server = Arc::new(Server::default());
    let mut d = Driver::new(Socket::default(), rt.spawner(), server.clone(), 1).unwrap();
    let h = Arc::new(hang);
    let heads = d.heads.clone();
    let open = || heads.load(Relaxed);
    let full = full_head();
    // The peer never acknowledges our SETTINGS: a refusal must not send GOAWAY.
    d.wire.io.frame(4, 0, 0, &[]);
    send_head(&mut d, 1, &full);
    pump(&mut d, &h, |d| d.tasks.len() == 1);
    let one = open();
    assert!(one > 65000 && one < HEADS / 16);
    let fit = HEADS / one;
    for n in 1..fit as u32 {
        send_head(&mut d, 2 * n + 1, &full);
        pump(&mut d, &h, |d| d.tasks.len() == n as usize + 1);
    }
    let over = 2 * fit as u32 + 1;
    send_head(&mut d, over, &full);
    refused(&mut d, &h, over);
    assert_eq!((fit, d.tasks.len(), open()), (16, 16, fit * one));
    assert_eq!(d.budget.used.load(Relaxed), BASE + fit * (32 * 1024 + one));
    assert!(d.wire.io.frames().iter().all(|f| f.0 != 7));
    // Another stream of the connection still fits beside them.
    d.wire.io.frame(1, 4, over + 2, GET);
    pump(&mut d, &h, |d| d.tasks.len() == fit + 1);
    let small = open() - fit * one;
    // The peer's reset and the end of the handler give one head back.
    d.wire.io.frame(3, 0, 1, &[0; 4]);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(open(), (fit - 1) * one + small);
    send_head(&mut d, over + 4, &full);
    pump(&mut d, &h, |d| d.tasks.len() == fit + 1);
    assert_eq!(open(), fit * one + small);
    // Exactly the limit is admitted, one byte more is not.
    for (id, extra) in [(over + 6, 0), (over + 8, 1)] {
        let padding = HEADS - small - open() + extra;
        heads.fetch_add(padding, Relaxed);
        d.wire.io.frame(1, 4, id, GET);
        if extra == 0 {
            pump(&mut d, &h, |d| d.tasks.len() == fit + 2);
            assert_eq!(open(), HEADS);
        } else {
            refused(&mut d, &h, id);
            assert_eq!(d.tasks.len(), fit + 2);
        }
        heads.fetch_sub(padding, Relaxed);
    }
    // The connection goes with its handlers still running.
    drop(d);
    drop(rt);
    assert_eq!((open(), server.0.load(Relaxed)), (0, 0));
}

#[test]
fn d15_every_exit_gives_the_open_head_back() {
    let full = full_head();
    let rt = test_runtime(256);
    let server = Arc::new(Server::default());
    let mut d = Driver::new(Socket::default(), rt.spawner(), server.clone(), 1).unwrap();
    let heads = d.heads.clone();
    let open = || heads.load(Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    let admitted = CancellationToken::new();
    let start = admitted.clone();
    let respond = Arc::new(ritsu::sync::Notify::new());
    let gate = respond.clone();
    let h = Arc::new(move |mut x: Endpoint| {
        let tx = tx.clone();
        let start = start.clone();
        let gate = gate.clone();
        async move {
            start.cancelled().await;
            match x.stream_id {
                // Returns without a response.
                1 => Ok(()),
                3 => panic!("the handler fails"),
                // Hands the exchange on and returns.
                5 => tx.send(x).map_err(drop),
                7 => {
                    gate.notified().await;
                    x.respond(Response::new(Status::OK), Headers::new()).await
                }
                _ => hang(x).await,
            }
        }
    });
    d.wire.io.frame(4, 0, 0, &[]);
    for id in [1, 3, 5, 7, 9] {
        send_head(&mut d, id, &full);
    }
    pump(&mut d, &h, |d| d.tasks.len() == 5);
    d.wire.io.frame(4, 1, 0, &[]);
    let one = open() / 5;
    admitted.cancel();
    for _ in 0..3 {
        join(&rt, &mut d);
        d.turn(&mut cx(), 0, &h).unwrap();
    }
    // The handler cannot return until the driver flushes its response.
    respond.notify_one();
    pump(&mut d, &h, |d| {
        use std::task::Poll;
        let joined = std::pin::pin!(d.tasks.join_next()).poll(&mut cx());
        let Poll::Ready(Some((_, result))) = joined else {
            assert!(joined.is_pending(), "missing responding task");
            return false;
        };
        d.joined(result.unwrap());
        true
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    // The handed-on exchange and the waiting handler still hold theirs.
    pump(&mut d, &h, |_| open() == 2 * one);
    drop(rx.try_recv().unwrap());
    pump(&mut d, &h, |_| open() == one);
    // The 300 s age of the stream ends the last one.
    d.turn(&mut cx(), 300_000, &h).unwrap();
    join(&rt, &mut d);
    d.turn(&mut cx(), 300_000, &h).unwrap();
    assert_eq!(open(), 0);
    drop(d);
    assert_eq!(server.0.load(Relaxed), 0);

    // No task slot is left for the handler of the second stream.
    let rt = test_runtime(1);
    let mut d = Driver::new(Socket::default(), rt.spawner(), server.clone(), 1).unwrap();
    let heads = d.heads.clone();
    let h = Arc::new(hang);
    d.wire.io.frame(4, 0, 0, &[]);
    send_head(&mut d, 1, &full);
    pump(&mut d, &h, |d| d.tasks.len() == 1);
    send_head(&mut d, 3, &full);
    refused(&mut d, &h, 3);
    assert_eq!(heads.load(Relaxed), one);
    drop(d);
    drop(rt);
    assert_eq!((heads.load(Relaxed), server.0.load(Relaxed)), (0, 0));
}

#[test]
fn idle_admission_for_each_protocol() {
    let config = ServeConfig::default();
    assert!(config.max_connections >= 1024);
    let mut cases = vec![(1024, 512 * MIB)];
    if let Some(limit) = MIB.checked_mul(5120) {
        cases.push((10000, limit));
    }
    for (n, limit) in cases {
        for h2 in [false, true] {
            let server = Arc::new(Server(Default::default(), limit));
            let connections: Vec<_> = (0..n)
                .map(|_| {
                    if h2 {
                        Budget::new(server.clone())
                    } else {
                        Budget::http1(server.clone(), config.connection.limits)
                    }
                    .unwrap()
                })
                .collect();
            let charge = connections[0].used.load(Relaxed);
            // Match the allocation ceilings in tests/idle_memory.rs.
            assert_eq!(charge, if h2 { 458752 } else { 226544 });
            assert_eq!(server.0.load(Relaxed), n * charge);
            eprintln!("h2={h2}: admitted {n}, charge {charge} bytes each");
            drop(connections);
            assert_eq!(server.0.load(Relaxed), 0);
        }
    }
    let mut limits = config.connection.limits;
    limits.headers = usize::MAX;
    assert!(Budget::http1(Arc::default(), limits).is_none());
}

#[test]
fn empty_finish_needs_no_budget_reference_at_full_output() {
    let budget = Budget::new(Arc::default()).unwrap();
    let _full = budget.reserve(MIB, true).unwrap();
    let refs = Arc::strong_count(&budget);
    let finish = Command::new(&budget, false, true, &[]).unwrap();
    assert_eq!(Arc::strong_count(&budget), refs);
    assert!(Command::new(&budget, false, true, &[1]).is_err());
    drop(finish);
    assert_eq!(budget.output.load(Relaxed), MIB);
}

#[test]
fn budget_cancel_at_grant() {
    for retry in [false, true] {
        let (rt, mut d) = setup();
        d.wire.io.frame(1, 5, 1, GET);
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x: Endpoint| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        d.turn(&mut cx(), 0, &h).unwrap();
        join(&rt, &mut d);
        let x = rx.try_recv().unwrap();
        let b = &d.budget;
        let baseline = b.used.load(Relaxed);
        let full = b.reserve(MIB, true).unwrap();
        let mut send = Box::pin(x.send(true, true, &[1]));
        assert!(send.as_mut().poll(&mut cx()).is_pending());
        assert_eq!(b.used.load(Relaxed), baseline + MIB);
        drop(full);
        assert!(b.relieved());
        x.mail.changed.notify_one();
        if retry {
            assert!(send.as_mut().poll(&mut cx()).is_pending());
            assert_eq!(b.output.load(Relaxed), 1);
        }
        drop(send);
        assert_eq!(b.output.load(Relaxed), 0);
        assert_eq!(b.used.load(Relaxed), baseline);
    }
}

#[test]
fn budget_cancel_at_limit() {
    let server = Arc::new(Server(AtomicUsize::new(0), BASE + PAGE));
    let b = Budget::new(server.clone()).unwrap();
    let mut holder = Box::pin(async {
        let _held = b.reserve(PAGE, true).unwrap();
        pending::<()>().await;
    });
    assert!(holder.as_mut().poll(&mut cx()).is_pending());
    assert!(b.reserve(1, false).is_none());
    std::thread::scope(|s| {
        let worker = s.spawn(|| b.reserve(PAGE, true));
        drop(holder);
        let held = worker.join().unwrap();
        let bytes = if held.is_some() { PAGE } else { 0 };
        assert_eq!(server.0.load(Relaxed), BASE + bytes);
        assert_eq!(b.output.load(Relaxed), bytes);
    });
    let held = b.reserve(PAGE, true).unwrap();
    assert!(std::panic::catch_unwind(move || {
        let _held = held;
        panic!("holder unwound");
    })
    .is_err());
    assert_eq!(b.output.load(Relaxed), 0);
    assert_eq!(b.used.load(Relaxed), BASE);
    drop(b);
    assert_eq!(server.0.load(Relaxed), 0);
}

#[test]
fn concurrent_growth_cannot_overbook() {
    use std::sync::Barrier;
    let server = Arc::new(Server::default());
    let barrier = Barrier::new(40);
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for _ in 0..40 {
            let b = Budget::new(server.clone()).unwrap();
            let gate = &barrier;
            workers.push(scope.spawn(move || {
                gate.wait();
                let mut held = Vec::new();
                // Stop short of the local limit so only the shared cap can reject a page.
                for _ in 0..15 * MIB / PAGE {
                    let Some(charge) = b.reserve(PAGE, false) else {
                        break;
                    };
                    held.push(charge);
                    assert!(b.used.load(Relaxed) <= 16 * MIB);
                }
                (b, held)
            }));
        }
        let held: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        // No successful allocation was returned, so the final sum is the peak.
        let pages: usize = held.iter().map(|(_, pages)| pages.len()).sum();
        assert_eq!(40 * BASE + pages * PAGE, 512 * MIB);
        assert_eq!(server.0.load(Relaxed), 512 * MIB);
        eprintln!(
            "40 connections: peak {} bytes, limit {}",
            server.0.load(Relaxed),
            server.1
        );
    });
    assert_eq!(server.0.load(Relaxed), 0);
}

#[test]
fn hundred_large_replies_wait_for_output_space() {
    let (rt, mut d) = setup();
    let h = Arc::new(|mut x: Endpoint| async move {
        x.respond(
            Response::new(Status::OK).body(vec![7; 3 * PAGE]),
            Headers::new(),
        )
        .await
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 0, 0, 0]);
    d.wire.io.frame(8, 0, 0, &(8 * MIB as u32).to_be_bytes());
    for id in (1..200).step_by(2) {
        d.wire.io.frame(1, 5, id, GET);
    }
    let reset = |d: &Driver<Socket>| d.wire.io.frames().iter().any(|f| f.0 == 3);
    pump(&mut d, &h, |d| {
        reset(d) || d.budget.output.load(Relaxed) > MIB - PAGE
    });
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 1, 0, 0]);
    pump(&mut d, &h, |d| {
        assert!(!reset(d), "a full connection failed a reply");
        assert!(d.budget.output.load(Relaxed) <= MIB);
        d.wire
            .io
            .frames()
            .iter()
            .filter(|f| f.0 == 0 && f.1 == 1)
            .count()
            == 100
    });
    let frames = d.wire.io.frames();
    let bytes: usize = frames.iter().filter(|f| f.0 == 0).map(|f| f.3.len()).sum();
    assert_eq!(bytes, 300 * PAGE);
    for _ in 0..100 {
        join(&rt, &mut d);
    }
    assert_eq!(d.budget.output.load(Relaxed), 0);
}

#[test]
fn replies_that_found_the_output_full_are_woken_without_a_timer() {
    let rt = Runtime::new(4, 256).unwrap();
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[0, 4, 0, 1, 0, 0]);
    io.frame(8, 0, 0, &(8 * MIB as u32).to_be_bytes());
    for id in (1..200).step_by(2) {
        io.frame(1, 5, id, GET);
    }
    // Slower than the handlers, so that they fill the output.
    io.write = 4096;
    let d = Driver::new(io, rt.spawner(), Arc::default(), 1).unwrap();
    let stop = CancellationToken::new();
    let (done, finished) = (AtomicUsize::new(0), stop.clone());
    let h = Arc::new(move |mut x: Endpoint| {
        let reply = async move {
            x.respond(
                Response::new(Status::OK).body(vec![7; 3 * PAGE]),
                Headers::new(),
            )
            .await
        };
        // The last admission stops the driver, which then drains every reply.
        if done.fetch_add(1, Relaxed) == 99 {
            finished.cancel();
        }
        reply
    });
    // The clock stands still, so a lost wake stops the connection.
    let run = d.run(Clock::default(), stop, ServeConfig::default(), h);
    let task = rt.spawn(run).unwrap();
    let result = rt
        .block_on(ritsu::time::timeout(Duration::from_secs(20), task))
        .unwrap()
        .unwrap();
    assert_eq!(result, (Ok(()), 0));
}

#[test]
fn built_in_replies_need_no_output_space() {
    let (rt, mut d) = setup();
    let h = Arc::new(|_x: Endpoint| async { Ok(()) });
    let _full = d.budget.reserve(MIB, true).unwrap();
    d.wire.io.frame(1, 5, 1, b"\x02\x07CONNECT\x01\x05x:443");
    d.wire.io.frame(1, 5, 3, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    d.turn(&mut cx(), 0, &h).unwrap();
    let frames = d.wire.io.frames();
    assert!(frames.contains(&(1, 5, 1, &b"\x08\x03501"[..])));
    assert!(frames.contains(&(1, 5, 3, &b"\x8e"[..])));
}

#[test]
fn discarded_data_after_reset_returns_only_connection_credit() {
    let (_rt, mut d) = setup();
    let h = Arc::new(hang);
    d.wire.io.frame(1, 4, 1, GET);
    d.wire.io.frame(3, 0, 1, &[0; 4]);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.out.clear();
    d.wire.io.frame(0, 8, 1, &[1, 42, 0]);
    d.turn(&mut cx(), 1, &h).unwrap();
    assert_eq!(d.wire.io.frames(), [(8, 0, 0, &[0, 0, 0, 3][..])]);
    assert!(d.tasks.is_empty());
}

#[test]
fn data_pages_expire_or_fail_without_waiting() {
    for remaining in [None, Some(PAGE - 1), Some(0)] {
        let (rt, mut d) = setup();
        let h = Arc::new(hang);
        d.wire.io.frame(1, 4, 1, GET);
        d.turn(&mut cx(), 0, &h).unwrap();
        d.wire.io.frame(4, 1, 0, &[]);
        let before = d.budget.used.load(Relaxed);
        // Even a one-byte payload needs a whole page.
        let hold = remaining.map(|left| d.budget.reserve(16 * MIB - before - left, false).unwrap());
        d.wire.io.frame(0, 0, 1, b"x");
        let result = d.turn(&mut cx(), 1, &h);
        if hold.is_some() {
            result.unwrap();
            assert!(d.wire.io.frames().contains(&(3, 0, 1, &[0, 0, 0, 8][..])));
            assert!(d.wire.io.frames().contains(&(8, 0, 0, &[0, 0, 0, 1][..])));
            assert!(d.budget.used.load(Relaxed) <= 16 * MIB);
            join(&rt, &mut d);
            drop(hold);
            assert_eq!(d.budget.used.load(Relaxed), BASE);
        } else {
            result.unwrap();
            assert_eq!(d.budget.used.load(Relaxed), before + PAGE);
            d.turn(&mut cx(), 30001, &h).unwrap();
            join(&rt, &mut d);
            assert_eq!(d.budget.used.load(Relaxed), BASE);
        }
    }
}

#[test]
fn window_remainders_preserve_page_alignment() {
    let (rt, mut d) = setup();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.wire.io.frame(1, 4, 1, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    let mut x = rx.try_recv().unwrap();
    d.wire.io.frame(0, 0, 1, &[1; PAGE]);
    d.turn(&mut cx(), 1, &h).unwrap();
    d.turn(&mut cx(), 1, &h).unwrap();
    assert_eq!(rt.block_on(x.read_chunk()).unwrap(), [1; PAGE]);
    // A window boundary can leave a tiny DATA before the next full page.
    for n in [1, 2, 3] {
        d.wire.io.frame(0, 0, 1, &vec![2; n]);
        d.wire.read(&mut cx(), 2).unwrap();
        assert_eq!(d.wire.end, 9);
        d.turn(&mut cx(), 2, &h).unwrap();
        assert_eq!(d.frames, 1);
        assert_eq!(rt.block_on(x.read_chunk()).unwrap(), vec![2; n]);
    }
    // No prefetch when the peer paused for window credit.
    d.wire.io.frame(0, 0, 1, &[3]);
    d.wire.io.frame(0, 1, 1, &[4; PAGE]);
    for _ in 0..2 {
        d.turn(&mut cx(), 3, &h).unwrap();
    }
    assert_eq!(rt.block_on(x.read_chunk()).unwrap(), [3]);
    d.wire.read(&mut cx(), 3).unwrap();
    assert_eq!(d.wire.end, 9);
    d.turn(&mut cx(), 3, &h).unwrap();
    assert_eq!(d.wire.incoming, Some((1, 1, PAGE, 0)));
    d.turn(&mut cx(), 3, &h).unwrap();
    assert_eq!(rt.block_on(x.read_chunk()).unwrap(), [4; PAGE]);
}

#[test]
fn remainder_keeps_every_prefix_of_the_following_header() {
    for prefix in 1..=9 {
        let (rt, mut d) = setup();
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x: Endpoint| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        d.wire.io.frame(1, 4, 1, GET);
        d.turn(&mut cx(), 0, &h).unwrap();
        join(&rt, &mut d);
        let mut x = rx.try_recv().unwrap();
        d.wire.io.frame(0, 0, 1, &[42]);
        d.wire.io.frame(0, 1, 1, &[43; PAGE]);
        d.wire.io.read = 9;
        d.wire.read(&mut cx(), 1).unwrap();
        d.wire.io.read = 1 + prefix;
        d.turn(&mut cx(), 2, &h).unwrap();
        assert_eq!(d.wire.end, prefix);
        assert_eq!(rt.block_on(x.read_chunk()).unwrap(), [42]);
        d.wire.io.read = 0;
        d.turn(&mut cx(), 3, &h).unwrap();
        assert_eq!(d.wire.deadline(), 10002);
        assert!(std::pin::pin!(x.read_chunk()).poll(&mut cx()).is_pending());
        d.wire.io.read = PAGE;
        for _ in 0..2 {
            d.turn(&mut cx(), 4, &h).unwrap();
        }
        assert_eq!(rt.block_on(x.read_chunk()).unwrap(), [43; PAGE]);
        assert!(rt.block_on(x.read_chunk()).unwrap().is_empty());
    }
}

#[test]
fn split_data_moves_the_read_page_and_preserves_the_next_frame() {
    for first in [5, 9, 10, PAGE] {
        let (rt, mut d) = setup();
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x: Endpoint| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        d.wire.io.frame(1, 4, 1, GET);
        d.turn(&mut cx(), 0, &h).unwrap();
        join(&rt, &mut d);
        let mut x = rx.try_recv().unwrap();
        let base = d.budget.used.load(Relaxed);
        let page = d.wire.buf.as_ptr();
        let data: Vec<_> = (0..PAGE).map(|i| i as u8).collect();
        d.wire.io.frame(0, 0, 1, &data);
        d.wire.io.frame(0, 9, 1, &[2, 6, 7, 8, 0, 0]);
        d.wire.io.read = first;
        d.turn(&mut cx(), 1, &h).unwrap();
        d.wire.io.read = 0;
        d.turn(&mut cx(), 2, &h).unwrap();
        assert!(std::pin::pin!(x.read_chunk()).poll(&mut cx()).is_pending());
        assert_eq!(d.wire.deadline(), 10001);
        d.wire.io.read = 997;
        let reads = d.wire.io.reads;
        // One page, then a separate header and padded payload after a direct read.
        while !d.wire.io.input.is_empty() {
            assert!(d.wire.io.reads - reads < PAGE.div_ceil(997) + 2);
            d.turn(&mut cx(), 3, &h).unwrap();
        }
        if first >= 9 {
            assert_eq!(
                d.wire.io.reads - reads,
                (PAGE + 9 - first).div_ceil(997) + 2
            );
        }
        assert_eq!(d.budget.used.load(Relaxed), base + 2 * PAGE);
        let chunk = rt.block_on(x.read_chunk()).unwrap();
        assert_eq!(d.budget.used.load(Relaxed), base + PAGE);
        assert_eq!(chunk, data);
        if first >= 9 {
            assert_eq!(chunk.as_ptr(), page);
        }
        let mut one = [0];
        assert_eq!(rt.block_on(x.read(&mut one)), Ok(1));
        assert_eq!(one, [6]);
        assert_eq!(d.budget.used.load(Relaxed), base + PAGE);
        let tail = rt.block_on(x.read_chunk()).unwrap();
        assert_eq!(tail, [7, 8]);
        assert_eq!(d.budget.used.load(Relaxed), base);
        drop((chunk, tail));
        assert!(rt.block_on(x.read_chunk()).unwrap().is_empty());
        assert_eq!(d.budget.used.load(Relaxed), base);
    }
}

#[test]
fn shared_page_pressure_resets_only_the_upload() {
    let rt = Runtime::new(1, 256).unwrap();
    let server = Arc::new(Server(AtomicUsize::new(0), 2 * MIB));
    let other = Budget::new(server.clone()).unwrap();
    let mut d = Driver::new(Socket::default(), rt.spawner(), server.clone(), 1).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.wire.io.frame(4, 0, 0, &[]);
    d.wire.io.frame(1, 4, 1, GET);
    d.wire.io.frame(1, 5, 3, b"\x82\x86\x85\x01\x01x");
    d.wire.io.frame(0, 0, 1, &[1; PAGE - 128]);
    pump(&mut d, &h, |d| d.tasks.len() == 2);
    join(&rt, &mut d);
    join(&rt, &mut d);
    let (mut upload, mut sibling) = (rx.try_recv().unwrap(), rx.try_recv().unwrap());
    if upload.request.target() != "/" {
        std::mem::swap(&mut upload, &mut sibling);
    }
    let before = server.0.load(Relaxed);
    let mut response = std::pin::pin!(sibling.respond(Response::new(Status::OK), Headers::new()));
    assert!(response.as_mut().poll(&mut cx()).is_pending());
    let hold = other
        .reserve(server.1 - server.0.load(Relaxed), false)
        .unwrap();
    assert_eq!(server.0.load(Relaxed), server.1);
    d.wire.io.frame(0, 1, 1, &[2; 129]);
    d.turn(&mut cx(), 0, &h).unwrap();
    assert!(server.0.load(Relaxed) <= server.1 - PAGE);
    drop(hold);
    assert_eq!(rt.block_on(upload.read(&mut [0])), Err(()));
    assert_eq!(
        response.as_mut().poll(&mut cx()),
        std::task::Poll::Ready(Ok(()))
    );
    assert_eq!(server.0.load(Relaxed), before - PAGE);
    let frames = d.wire.io.frames();
    assert!(frames.iter().any(|f| f.0 == 1 && f.1 == 5 && f.2 == 3));
    assert_eq!(
        frames
            .iter()
            .filter(|f| f.0 == 3 || f.0 == 7)
            .copied()
            .collect::<Vec<_>>(),
        [(3, 0, 1, &[0, 0, 0, 8][..])]
    );
    assert!(frames.contains(&(8, 0, 0, &(PAGE as u32 + 1).to_be_bytes()[..])));
    assert!(!frames.iter().any(|f| f.0 == 8 && f.2 == 1));
    for _ in 1..4096 {
        d.wire.io.frame(0, 0, 1, b"x");
        d.turn(&mut cx(), 0, &h).unwrap();
    }
    d.wire.io.frame(0, 0, 1, b"x");
    assert_eq!(d.turn(&mut cx(), 0, &h), Err(FULL));
}

#[test]
fn a_refused_last_page_of_a_closed_stream_ends_the_read_at_the_flush() {
    let rt = test_runtime(256);
    let server = Arc::new(Server(AtomicUsize::new(0), 2 * MIB));
    let other = Budget::new(server.clone()).unwrap();
    let mut d = Driver::new(Socket::default(), rt.spawner(), server.clone(), 1).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.wire.io.frame(4, 0, 0, &[]);
    d.wire.io.frame(1, 4, 1, GET);
    pump(&mut d, &h, |d| d.tasks.len() == 1);
    join(&rt, &mut d);
    let mut upload = rx.try_recv().unwrap();
    // The reply is selected, which closes the local side, but cannot be written.
    d.wire.io.write = 0;
    let mut response = Box::pin(upload.respond(Response::new(Status::OK), Headers::new()));
    assert!(response.as_mut().poll(&mut cx()).is_pending());
    d.turn(&mut cx(), 0, &h).unwrap();
    let hold = other
        .reserve(server.1 - server.0.load(Relaxed), false)
        .unwrap();
    // The last DATA closes the stream, and no page can be had for it.
    d.wire.io.frame(0, 1, 1, &[2; 129]);
    d.turn(&mut cx(), 0, &h).unwrap();
    drop(hold);
    d.wire.io.write = usize::MAX;
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(
        response.as_mut().poll(&mut cx()),
        std::task::Poll::Ready(Ok(()))
    );
    drop(response);
    // Both sides had ended, so there is nothing to reset. The body is not complete.
    assert!(d.wire.io.frames().iter().all(|f| f.0 != 3 && f.0 != 7));
    assert_eq!(rt.block_on(upload.read(&mut [0])), Err(()));
}

#[test]
fn d4_reserve_control_before_read() {
    let (_rt, mut d) = setup();
    let h = Arc::new(hang);
    d.wire.io.write = 0;
    for i in 0..128 {
        if i != 0 {
            match i % 10 {
                0 => d.wire.io.frame(4, 0, 0, &[]),
                1 | 2 => d.wire.io.frame(6, 0, 0, &[0; 8]),
                _ => d.wire.io.frame(1, 5, i * 2 + 1, &[]),
            }
        }
        let result = d.turn(&mut cx(), (i / 50) as u64 * 1000, &h);
        assert_eq!(d.wire.controls.len(), i as usize + 1);
        if i != 127 {
            result.unwrap();
        }
    }
    let reads = d.wire.io.reads;
    assert_eq!(d.turn(&mut cx(), 3000, &h), Err(FULL));
    assert_eq!(d.wire.io.reads, reads);
}

async fn reply(mut x: Endpoint) -> Result<(), ()> {
    x.respond(
        Response::new(Status::OK).body(vec![1; CHUNK]),
        Headers::new(),
    )
    .await
}
#[test]
fn reset_passes_a_zero_window_reply() {
    let (rt, mut d) = setup();
    let h = Arc::new(reply);
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 0, 0, 0]);
    d.wire.io.frame(1, 5, 1, GET);
    pump(&mut d, &h, |d| d.queued_data() == CHUNK);
    d.wire.io.frame(4, 1, 0, &[]);
    d.wire.io.frame(1, 5, 3, &[]);
    d.turn(&mut cx(), 0, &h).unwrap();
    assert!(d.wire.io.frames().iter().any(|f| f.0 == 3 && f.2 == 3));
    assert_eq!(d.queued_data(), CHUNK);
    d.wire.io.frame(3, 0, 1, &[0; 4]);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    assert_eq!(d.budget.output.load(Relaxed), 0);
}

#[test]
fn d6_reset_returns_queued_capacity_immediately() {
    let (rt, mut d) = setup();
    let h = Arc::new(reply);
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 0, 0, 0]);
    d.wire.io.frame(1, 5, 1, GET);
    pump(&mut d, &h, |d| d.queued_data() == CHUNK);
    assert_eq!(d.budget.output.load(Relaxed), CHUNK);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(3, 0, 1, &[0; 4]);
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(d.budget.output.load(Relaxed), 0);
    join(&rt, &mut d);
    assert!(d.wire.io.frames().iter().all(|f| f.0 != 0));
}

#[test]
fn blocked_stream_yields_to_its_sibling_then_resumes_on_credit() {
    let (rt, mut d) = setup();
    let h = Arc::new(reply);
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 0, 0, 0]);
    for id in [1, 3] {
        d.wire.io.frame(1, 5, id, GET);
    }
    pump(&mut d, &h, |d| d.queued_data() == 2 * CHUNK);
    for id in [3, 1] {
        d.wire.io.frame(8, 0, id, &(CHUNK as u32).to_be_bytes());
        d.turn(&mut cx(), 0, &h).unwrap();
        let frames = d.wire.io.frames();
        let last = frames.last().unwrap();
        assert_eq!((last.0, last.1, last.2, last.3.len()), (0, 1, id, CHUNK));
        join(&rt, &mut d);
    }
    assert_eq!(d.budget.output.load(Relaxed), 0);
}

#[test]
fn d9_tiny_frames_yield_to_a_second_connection() {
    let (rt, mut d) = setup();
    let h = Arc::new(hang);
    for _ in 0..1000 {
        d.wire.io.frame(99, 0, 0, &[]);
    }
    let mut peer = Driver::new(Socket::default(), rt.spawner(), Arc::default(), 2).unwrap();
    peer.wire.io.frame(4, 0, 0, &[]);
    peer.wire.io.frame(6, 0, 0, &[1; 8]);
    let mut turns = 0;
    let mut count = 0;
    while count < 1001 {
        let before = d.wire.io.out.len();
        let old = d.wire.io.frames().len();
        d.turn(&mut cx(), 0, &h).unwrap();
        turns += 1;
        count += d.frames;
        assert!(d.frames + d.wire.io.frames().len() - old <= 64);
        assert!(PAGE + d.wire.io.out.len() - before <= 256 * 1024);
        if turns == 1 {
            peer.turn(&mut cx(), 0, &h).unwrap();
            assert!(peer.wire.io.frames().contains(&(6, 1, 0, &[1; 8][..])));
            assert!(count < 1001);
        }
    }
    assert!(turns >= 16);
}

async fn ok(mut x: Endpoint) -> Result<(), ()> {
    x.respond(Response::new(Status::OK), Headers::new()).await
}
#[test]
fn replace_at_100_concurrent_streams_before_join() {
    let (rt, mut d) = setup();
    let h = Arc::new(ok);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    for id in (1..200).step_by(2) {
        d.wire.io.frame(1, 5, id, GET);
    }
    for n in 1..=200 {
        pump(&mut d, &h, |d| {
            let frames = d.wire.io.frames();
            assert!(!frames.iter().any(|f| matches!(f.0, 3 | 7)));
            frames.iter().filter(|f| f.0 == 1 && f.1 == 5).count() >= n
        });
        if n <= 100 {
            d.wire.io.frame(1, 5, 199 + 2 * n as u32, GET);
            d.turn(&mut cx(), 0, &h).unwrap();
            assert_eq!(d.tasks.len(), 101);
        }
        join(&rt, &mut d);
    }
}

#[test]
fn d12_early_success_flushes_before_65_no_error_resets() {
    let (rt, mut d) = setup();
    let h = Arc::new(ok);
    d.wire.io.flush = false;
    for i in 0..65 {
        d.wire.io.frame(1, 4, 2 * i + 1, GET);
    }
    pump(&mut d, &h, |d| {
        d.wire.io.frames().iter().filter(|f| f.0 == 1).count() == 65
    });
    assert!(!d.wire.io.frames().iter().any(|f| f.0 == 3));
    d.wire.io.flush = true;
    pump(&mut d, &h, |d| {
        d.wire.io.frames().iter().filter(|f| f.0 == 3).count() == 65
    });
    for i in 0..65 {
        assert!(d.wire.io.frames().contains(&(3, 0, 2 * i + 1, &[0; 4][..])));
        join(&rt, &mut d);
    }
}

#[test]
fn cleanup_and_late_join_leave_one_early_reply() {
    use std::task::Poll;

    for join_first in [false, true] {
        let (rt, mut d) = setup();
        let base = d.budget.used.load(Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x: Endpoint| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        d.wire.io.frame(1, 4, 1, GET);
        d.turn(&mut cx(), 0, &h).unwrap();
        let x = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        if join_first {
            join(&rt, &mut d);
        }
        {
            let mut send = std::pin::pin!(x.send(true, true, b"\x89"));
            assert!(send.as_mut().poll(&mut cx()).is_pending());
            d.turn(&mut cx(), 0, &h).unwrap();
            assert!(!d.wire.io.frames().iter().any(|f| f.0 == 3));
            // The peer reset crosses the cleanup reset before the sender repolls.
            d.wire.io.frame(3, 0, 1, &8u32.to_be_bytes());
            d.turn(&mut cx(), 0, &h).unwrap();
            assert_eq!(send.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
        }
        drop(x);
        if !join_first {
            join(&rt, &mut d);
        }
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.budget.used.load(Relaxed), base);
        let frames: Vec<_> = d
            .wire
            .io
            .frames()
            .into_iter()
            .filter(|f| f.2 == 1)
            .collect();
        assert_eq!(frames, [(1, 5, 1, &b"\x89"[..]), (3, 0, 1, &[0; 4][..])]);
    }
}

#[test]
fn d13_one_goaway_before_settings_ack_and_finish_admitted_requests() {
    let (rt, mut d) = setup();
    let h = Arc::new(ok);
    for i in 0..165 {
        d.wire.io.frame(1, 5, 2 * i + 1, GET);
    }
    pump(&mut d, &h, |d| {
        d.wire.io.frames().iter().filter(|f| f.0 == 1).count() == 100
    });
    let frames = d.wire.io.frames();
    let cuts: Vec<_> = frames.iter().filter(|f| f.0 == 7).map(|f| f.3).collect();
    assert_eq!(cuts, [&[0, 0, 0, 199, 0, 0, 0, 0][..]]);
    assert_eq!(frames.iter().filter(|f| f.0 == 3).count(), 1);
    assert!(frames
        .iter()
        .filter(|f| f.0 == 1)
        .all(|f| f.2 <= 199 && f.1 == 5));
    for _ in 0..100 {
        join(&rt, &mut d);
    }
    assert!(d.tasks.is_empty());
}

#[test]
fn half_window_grants_never_precede_consumption_or_follow_stream_end() {
    let (rt, mut d) = setup();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.wire.io.frame(1, 4, 1, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    let mut x = rx.try_recv().unwrap();
    assert!(d
        .wire
        .io
        .frames()
        .contains(&(8, 0, 0, &((MIB - 65535) as u32).to_be_bytes()[..])));
    for i in 1..=64 {
        d.wire.io.out.clear();
        d.wire.io.frame(0, u8::from(i == 64), 1, &[i; PAGE]);
        d.turn(&mut cx(), 0, &h).unwrap();
        if i > 1 {
            assert_eq!(d.wire.incoming, Some((1, u8::from(i == 64), PAGE, 0)));
        }
        d.turn(&mut cx(), 0, &h).unwrap();
        assert!(d.wire.io.out.is_empty());
        let mut page = [0; PAGE];
        assert_eq!(rt.block_on(x.read(&mut page)), Ok(PAGE));
        assert_eq!(page, [i; PAGE]);
        d.turn(&mut cx(), 0, &h).unwrap();
        let frames = d.wire.io.frames();
        let conn = i % 32 == 0;
        let stream = i % 2 == 0 && i < 64;
        assert_eq!(frames.len(), usize::from(conn) + usize::from(stream));
        if conn {
            assert!(frames.contains(&(8, 0, 0, &524288u32.to_be_bytes()[..])));
        }
        if stream {
            assert!(frames.contains(&(8, 0, 1, &32768u32.to_be_bytes()[..])));
        }
    }
    assert_eq!(rt.block_on(x.read(&mut [0])), Ok(0));
}

// Nothing is left to consume, so only the arrival can make the grant due.
#[test]
fn a_window_spent_on_padding_opens_again_without_a_read() {
    let (_rt, mut d) = setup();
    let h = Arc::new(hang);
    d.wire.io.frame(1, 4, 1, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    let mut room = 65_535;
    for _ in 0..3 * 256 {
        d.wire.io.out.clear();
        d.wire.io.frame(0, 8, 1, &[&[255][..], &[0; 255]].concat());
        d.turn(&mut cx(), 0, &h).unwrap();
        room -= 256;
        for f in d.wire.io.frames().iter().filter(|f| (f.0, f.2) == (8, 1)) {
            room += i64::from(u32::from_be_bytes(f.3.try_into().unwrap()));
        }
        assert!((32_000..=65_535).contains(&room), "{room}");
    }
}

#[test]
fn d14_consumption_alone_flushes_both_grants_or_stall_cancels() {
    for consume in [true, false] {
        let (rt, mut d) = setup();
        let gate = Arc::new(ritsu::sync::Notify::new());
        let start = gate.clone();
        let h = Arc::new(move |mut x: Endpoint| {
            let start = start.clone();
            async move {
                start.notified().await;
                let mut n = 0;
                let mut page = vec![0; PAGE];
                while n < 65535 {
                    n += x.read(&mut page).await?;
                }
                hang(x).await
            }
        });
        d.wire.io.frame(1, 4, 1, GET);
        for b in vec![1; 65535].chunks(PAGE) {
            d.wire.io.frame(0, 0, 1, b);
        }
        pump(&mut d, &h, |d| {
            d.wire.io.input.is_empty() && d.wire.pos == d.wire.end
        });
        d.wire.io.frame(4, 1, 0, &[]);
        d.turn(&mut cx(), 0, &h).unwrap();
        let from = d.wire.io.frames().len();
        if consume {
            gate.notify_one();
            rt.block_on(ritsu::time::timeout(
                Duration::from_secs(5),
                d.budget.ready.notified(),
            ))
            .unwrap();
            pump(&mut d, &h, |d| {
                [0, 1].iter().all(|id| {
                    d.wire.io.frames()[from..]
                        .iter()
                        .filter(|f| f.0 == 8 && f.2 == *id)
                        .map(|f| u32::from_be_bytes(f.3.try_into().unwrap()))
                        .sum::<u32>()
                        == 65535
                })
            });
            assert_eq!(d.wire.flushed, d.wire.selected);
        } else {
            d.turn(&mut cx(), 29999, &h).unwrap();
            assert_eq!(d.wire.io.frames().len(), from);
            d.turn(&mut cx(), 30000, &h).unwrap();
            assert!(d.wire.io.frames().contains(&(3, 0, 1, &[0, 0, 0, 8][..])));
            join(&rt, &mut d);
        }
    }
}

#[test]
fn a_peer_that_never_closes_is_left_after_the_drain_timeout() {
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    io.frame(0, 0, 0, &[]);
    // A peer that sends without an end after the error, and never closes.
    struct Endless(Socket);
    impl ritsu::io::PollRead for Endless {
        fn poll_read(
            &mut self,
            s: &mut ritsu::io::PollState,
            cx: &mut std::task::Context<'_>,
            dst: &mut [u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            if self.0.input.is_empty() {
                return std::task::Poll::Ready(Ok(dst.len()));
            }
            self.0.poll_read(s, cx, dst)
        }
    }
    impl ritsu::io::PollWrite for Endless {
        fn poll_write(
            &mut self,
            s: &mut ritsu::io::PollState,
            cx: &mut std::task::Context<'_>,
            src: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            self.0.poll_write(s, cx, src)
        }
        fn poll_write_vectored(
            &mut self,
            s: &mut ritsu::io::PollState,
            cx: &mut std::task::Context<'_>,
            v: &[std::io::IoSlice<'_>],
        ) -> std::task::Poll<std::io::Result<usize>> {
            self.0.poll_write_vectored(s, cx, v)
        }
        fn poll_close_write(
            &mut self,
            s: &mut ritsu::io::PollState,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            self.0.poll_close_write(s, cx)
        }
    }
    let rt = Runtime::new(1, 256).unwrap();
    let d = Driver::new(Endless(io), rt.spawner(), Arc::default(), 1).unwrap();
    let clock = Clock::default();
    let run = d.run(
        clock.clone(),
        CancellationToken::new(),
        ServeConfig::default(),
        Arc::new(hang),
    );
    let mut run = std::pin::pin!(run);
    for _ in 0..100 {
        assert!(run.as_mut().poll(&mut cx()).is_pending());
    }
    clock.advance(999);
    assert!(run.as_mut().poll(&mut cx()).is_pending());
    clock.advance(1);
    let result = rt
        .block_on(ritsu::time::timeout(Duration::from_secs(5), run))
        .unwrap();
    assert_eq!(result, (Err(Error::Protocol), 0));
}

#[test]
fn a_connection_that_ends_in_order_did_not_fail() {
    let rt = Runtime::new(1, 256).unwrap();
    let end = |mut d: Driver<Socket>, advance: u64| {
        d.wire.io.ended = advance == 0;
        let clock = Clock::default();
        let mut config = ServeConfig::default();
        let h = Arc::new(hang);
        // A handler that is busy after its reply keeps this long.
        config.cleanup = Duration::from_millis(250);
        let mut run = std::pin::pin!(d.run(clock.clone(), CancellationToken::new(), config, h));
        if advance != 0 {
            assert!(run.as_mut().poll(&mut cx()).is_pending());
            clock.advance(advance - 1);
            assert!(run.as_mut().poll(&mut cx()).is_pending());
            clock.advance(1);
        }
        let run = ritsu::time::timeout(Duration::from_secs(5), run);
        let (result, live) = rt.block_on(run).unwrap();
        assert_eq!(live, 0);
        result
    };
    let gone = Err(Error::Cancel);
    let (_rt, mut d) = setup();
    d.wire.io.input.clear();
    assert_eq!(end(d, 0), Ok(()));
    // The peer acknowledges our SETTINGS only after they were written.
    let greeted = || {
        let (rt, mut d) = setup();
        d.turn(&mut cx(), 0, &Arc::new(hang)).unwrap();
        d.wire.io.frame(4, 1, 0, &[]);
        (rt, d)
    };
    for (ty, flags, id, body, cut, expected) in [
        (6, 1, 0, &[0; 8][..], 0, Ok(())),
        (1, 5, 1, GET, 0, gone),
        (1, 4, 1, GET, 0, gone),
        // An unfinished field block, then half a frame.
        (1, 1, 1, GET, 0, gone),
        (6, 0, 0, &[0; 8], 4, gone),
    ] {
        let (_rt, mut d) = greeted();
        d.wire.io.frame(ty, flags, id, body);
        let len = d.wire.io.input.len() - cut;
        d.wire.io.input.truncate(len);
        assert_eq!(end(d, 0), expected, "frame {ty} flags {flags} cut {cut}");
    }

    // The client has its answer. The handler may still be busy.
    let (_rt, mut d) = setup();
    d.wire.io.frame(1, 5, 1, GET);
    let h = Arc::new(|x: Endpoint| async move {
        ok(x).await?;
        pending().await
    });
    pump(&mut d, &h, |d| d.wire.io.frames().iter().any(|f| f.0 == 1));
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(end(d, 0), Ok(()));

    let (_rt, d) = greeted();
    assert_eq!(end(d, 60000), Ok(()));
    let (_rt, mut d) = greeted();
    let h = Arc::new(hang);
    d.turn(&mut cx(), 0, &h).unwrap();
    let error = d.turn(&mut cx(), 60000, &h).unwrap_err();
    d.wire.fail(&mut cx(), 0, error);
    let frames = d.wire.io.frames();
    assert_eq!(frames.last(), Some(&(7, 0, 0, &[0; 8][..])));
}

#[test]
fn a_response_head_has_one_date_and_trailers_have_none() {
    use ritsu_http_proto::h2::hpack::{Block, Decoder};
    let dates = |kind, bytes: Vec<u8>| -> Vec<_> {
        let fields = Decoder::default().decode(kind, &bytes).unwrap();
        let dates = fields.into_iter().filter(|f| f.name == b"date");
        dates.map(|f| f.value).collect()
    };
    let head = Some((Status::NO_CONTENT, None));
    let own = Headers::from_pairs([("Date", "mine")]).unwrap();
    let sent = dates(Block::Head, block(head, &Headers::new()).unwrap());
    assert_eq!(sent.len(), 1);
    assert!(sent[0].len() == 29 && sent[0].ends_with(b" GMT"));
    assert_eq!(dates(Block::Head, block(head, &own).unwrap()), [b"mine"]);
    let end = Headers::from_pairs([("x", "y")]).unwrap();
    assert!(dates(Block::Trailers, block(None, &end).unwrap()).is_empty());
}

#[derive(Default)]
struct DeadlineWakes(AtomicUsize);
impl std::task::Wake for DeadlineWakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Relaxed);
    }
}

#[test]
fn a_parked_driver_wakes_at_the_stream_deadline() {
    use std::task::{Context, Waker};
    let (_rt, mut d) = setup();
    let h = Arc::new(hang);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    d.wire.io.frame(1, 4, 1, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    let clock = Clock::default();
    let mut config = ServeConfig::default();
    config.connection.body_timeout = Duration::from_millis(50);
    let mut run = std::pin::pin!(d.run(clock.clone(), CancellationToken::new(), config, h));
    let wakes = Arc::new(DeadlineWakes::default());
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(run.as_mut().poll(&mut cx).is_pending());
    let before = wakes.0.load(Relaxed);
    clock.advance(49);
    assert_eq!(wakes.0.load(Relaxed), before);
    clock.advance(1);
    assert_eq!(wakes.0.load(Relaxed), before + 1);
}

#[test]
fn empty_response_fields_still_encode_managed_fields() {
    use ritsu_http_proto::h2::hpack::{Block, Decoder};
    let empty = Headers::new();
    let head = Some((Status::OK, Some(0)));
    let fields = Decoder::default()
        .decode(Block::Head, &block(head, &empty).unwrap())
        .unwrap();
    assert_eq!(
        (&fields[0].name[..], &fields[0].value[..]),
        (&b":status"[..], &b"200"[..])
    );
    assert_eq!(
        (&fields[1].name[..], &fields[1].value[..]),
        (&b"content-length"[..], &b"0"[..])
    );
    assert_eq!(fields[2].name, b"date");
    assert_eq!(fields.len(), 3);
    assert!(block(None, &empty).unwrap().is_empty());
    let forbidden = Headers::from_pairs([("connection", "close")]).unwrap();
    assert!(block(head, &forbidden).is_err());
    assert!(block(None, &forbidden).is_err());
}

#[test]
fn staggered_stream_alarms_rearm_even_when_the_first_expires_during_registration() {
    use std::{
        sync::atomic::AtomicBool,
        task::{Context, Waker},
    };
    struct DuringArm {
        clock: Clock,
        expire: AtomicBool,
        samples: Arc<AtomicUsize>,
    }
    impl super::driver::Millis for DuringArm {
        fn ticks(&self) -> u64 {
            self.samples.fetch_add(1, Relaxed);
            self.clock.now()
        }
        fn until(&self, due: u64) -> impl Future + Send {
            if self.expire.swap(false, Relaxed) {
                self.clock.advance(due - self.clock.now());
            }
            self.clock.sleep_until(due)
        }
    }

    let rt = test_runtime(8);
    let spawner = rt.spawner();
    rt.block_on(
        rt.spawn(async move {
            for during_arm in [false, true] {
                let mut io = Socket::default();
                io.frame(4, 0, 0, &[]);
                let mut d = Driver::new(&mut io, spawner.clone(), Arc::default(), 1).unwrap();
                let handler = Arc::new(hang);
                d.turn(&mut cx(), 0, &handler).unwrap();
                d.wire.io.frame(4, 1, 0, &[]);
                d.wire.io.frame(1, 4, 1, GET);
                d.turn(&mut cx(), 0, &handler).unwrap();
                d.wire.io.frame(1, 4, 3, GET);
                d.turn(&mut cx(), 20, &handler).unwrap();

                let clock = Clock::default();
                clock.advance(20);
                let mut config = ServeConfig::default();
                config.connection.body_timeout = Duration::from_millis(50);
                config.connection.min_body_rate = None;
                let samples = Arc::new(AtomicUsize::new(0));
                let mut run = Box::pin(d.run(
                    DuringArm {
                        clock: clock.clone(),
                        expire: AtomicBool::new(during_arm),
                        samples: samples.clone(),
                    },
                    CancellationToken::new(),
                    config,
                    handler,
                ));
                let wakes = Arc::new(DeadlineWakes::default());
                let waker = Waker::from(wakes.clone());
                let mut cx = Context::from_waker(&waker);
                assert!(run.as_mut().poll(&mut cx).is_pending());
                if !during_arm {
                    assert_eq!(wakes.0.load(Relaxed), 0);
                    clock.advance(29);
                    assert_eq!(wakes.0.load(Relaxed), 0);
                    clock.advance(1);
                }
                assert_eq!(clock.now(), 50);
                assert_eq!(wakes.0.load(Relaxed), 1);
                assert!(run.as_mut().poll(&mut cx).is_pending());
                // The same waker must be enrolled for the sibling's later alarm.
                let before = wakes.0.load(Relaxed);
                clock.advance(19);
                assert_eq!(wakes.0.load(Relaxed), before);
                clock.advance(1);
                assert_eq!(wakes.0.load(Relaxed), before + 1);
                assert!(run.as_mut().poll(&mut cx).is_pending());
                assert_eq!(samples.load(Relaxed), 3);
                drop(run);
                assert_eq!(
                    io.frames()
                        .into_iter()
                        .filter(|f| f.0 == 3 || f.0 == 7)
                        .collect::<Vec<_>>(),
                    [
                        (3, 0, 1, &8u32.to_be_bytes()[..]),
                        (3, 0, 3, &8u32.to_be_bytes()[..])
                    ]
                );
            }
        })
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn expired_upload_returns_credit_and_the_connection_serves_another_request() {
    let (rt, mut d) = setup();
    let mut config = ServeConfig::default();
    config.connection.body_timeout = Duration::from_millis(50);
    config.connection.min_body_rate = None;
    d.configure(&config.connection);
    let h = Arc::new(hang);
    let base = d.budget.used.load(Relaxed);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    d.wire.io.frame(1, 4, 1, GET);
    d.wire.io.frame(0, 0, 1, b"unread");
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(d.tasks.len(), 1);
    assert!(d.budget.used.load(Relaxed) >= base + PAGE);
    d.wire.io.out.clear();

    d.turn(&mut cx(), 49, &h).unwrap();
    assert!(d.wire.io.frames().is_empty());
    d.turn(&mut cx(), 50, &h).unwrap();
    // An aborted handler's seat stays in the join set until reaped.
    assert_eq!(d.tasks.len(), 1);
    join(&rt, &mut d);
    assert!(d.tasks.is_empty());
    assert_eq!(d.budget.used.load(Relaxed), base);
    assert_eq!(d.budget.output.load(Relaxed), 0);
    assert_eq!(d.wire.io.frames(), [(3, 0, 1, &8u32.to_be_bytes()[..])]);

    // Closed-stream DATA forces the coalesced refund on the connection only.
    d.wire.io.frame(0, 1, 1, b"!");
    d.turn(&mut cx(), 51, &h).unwrap();
    assert_eq!(
        d.wire.io.frames(),
        [
            (3, 0, 1, &8u32.to_be_bytes()[..]),
            (8, 0, 0, &7u32.to_be_bytes()[..])
        ]
    );
    d.wire.io.frame(1, 5, 3, b"\x02\x07CONNECT\x01\x05x:443");
    d.turn(&mut cx(), 52, &h).unwrap();
    assert_eq!(
        d.wire.io.frames().last(),
        Some(&(1, 5, 3, &b"\x08\x03501"[..]))
    );
    assert_eq!(d.budget.used.load(Relaxed), base);
}

#[test]
fn decoded_body_end_remains_available_at_the_upload_deadline() {
    for trailers in [false, true] {
        let (rt, mut d) = setup();
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |endpoint: Endpoint| {
            tx.send(endpoint).unwrap();
            async { Ok(()) }
        });
        let mut config = ServeConfig::default();
        config.connection.body_timeout = Duration::from_millis(50);
        d.configure(&config.connection);
        d.turn(&mut cx(), 0, &h).unwrap();
        d.wire.io.frame(4, 1, 0, &[]);
        d.wire.io.frame(1, 4, 1, GET);
        d.wire.io.frame(0, u8::from(!trailers), 1, b"x");
        if trailers {
            let fields = Headers::from_pairs([("x-last", "yes")]).unwrap();
            d.wire.io.frame(1, 5, 1, &block(None, &fields).unwrap());
        }
        d.turn(&mut cx(), 0, &h).unwrap();
        d.turn(&mut cx(), 1, &h).unwrap();
        let mut endpoint = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        d.turn(&mut cx(), 51, &h).unwrap();
        assert!(!d.wire.io.frames().iter().any(|frame| frame.0 == 3));
        rt.block_on(ritsu::time::timeout(Duration::from_secs(5), async {
            assert_eq!(endpoint.read_chunk().await.unwrap(), b"x");
            assert!(endpoint.read_chunk().await.unwrap().is_empty());
        }))
        .unwrap();
        let fields = endpoint.trailers();
        assert_eq!(
            fields.as_ref().and_then(|h| h.get_str("x-last")),
            trailers.then_some("yes")
        );
    }
}

#[test]
fn age_alarm_includes_a_flushed_stream_with_a_live_handler() {
    use std::{
        sync::mpsc,
        task::{Context, Waker},
    };
    struct Ended(mpsc::Sender<()>);
    impl Drop for Ended {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    let (_rt, mut d) = setup();
    let (ended, closed) = mpsc::channel();
    let replied = Arc::new(AtomicUsize::new(0));
    let observed = replied.clone();
    let h = Arc::new(move |x: Endpoint| {
        let observed = observed.clone();
        let ended = ended.clone();
        async move {
            let _ended = Ended(ended);
            x.send(true, true, b"\x89").await?;
            observed.fetch_add(1, Relaxed);
            pending().await
        }
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    d.wire.io.frame(1, 5, 1, GET);
    pump(&mut d, &h, |_| replied.load(Relaxed) == 1);
    assert_eq!(d.tasks.len(), 1);

    let clock = Clock::default();
    clock.advance(299_500);
    let budget = d.budget.clone();
    let mut run = std::pin::pin!(d.run(
        clock.clone(),
        CancellationToken::new(),
        ServeConfig::default(),
        h
    ));
    let wakes = Arc::new(DeadlineWakes::default());
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    // Drain the handler's earlier publication wake before judging the alarm.
    for _ in 0..3 {
        assert!(run.as_mut().poll(&mut cx).is_pending());
        if budget.cancel_checks.load(Relaxed) != 0 {
            break;
        }
    }
    assert_eq!(budget.cancel_checks.load(Relaxed), 1, "driver did not park");
    let before = wakes.0.load(Relaxed);
    clock.advance(499);
    assert_eq!(wakes.0.load(Relaxed), before);
    clock.advance(1);
    if wakes.0.load(Relaxed) == before {
        // The protocol row is gone. This park began at 299,500, so its
        // one-second patrol reaches the retained handler by tick 300,500.
        clock.advance(500);
    }
    assert_eq!(wakes.0.load(Relaxed), before + 1, "missed the patrol bound");
    assert!(run.as_mut().poll(&mut cx).is_pending());
    closed.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn configured_deadlines_apply() {
    let h = Arc::new(hang);
    let start = |set: &dyn Fn(&mut crate::ServerConfig)| {
        let (rt, mut d) = setup();
        let mut config = crate::ServerConfig::default();
        set(&mut config);
        d.configure(&config);
        d.turn(&mut cx(), 0, &h).unwrap();
        d.wire.io.frame(4, 1, 0, &[]);
        d.turn(&mut cx(), 0, &h).unwrap();
        (rt, d)
    };
    let reset = |d: &Driver<Socket>| d.wire.io.frames().contains(&(3, 0, 1, &[0, 0, 0, 8][..]));
    let short = Duration::from_secs(5);

    let (_rt, mut d) = start(&|c| c.idle_timeout = short);
    d.turn(&mut cx(), 4999, &h).unwrap();
    assert_eq!(d.turn(&mut cx(), 5000, &h), Err(Error::NoError));

    // An upload without data.
    let (_rt, mut d) = start(&|c| c.body_timeout = short);
    d.wire.io.frame(1, 4, 1, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.turn(&mut cx(), 4999, &h).unwrap();
    assert!(!reset(&d));
    // Even a final DATA frame already waiting in the transport cannot renew the stall.
    d.wire.io.frame(0, 1, 1, b"x");
    d.turn(&mut cx(), 5000, &h).unwrap();
    assert!(reset(&d));
    let (_rt, mut d) = start(&|c| {
        (c.idle_timeout, c.body_timeout) = (Duration::MAX, Duration::MAX);
        c.min_body_rate = None;
    });
    d.wire.io.frame(1, 4, 1, GET);
    for now in [0, 40_000, 299_999] {
        d.turn(&mut cx(), now, &h).unwrap();
        assert!(!reset(&d));
    }
    d.turn(&mut cx(), 300_000, &h).unwrap();
    assert!(reset(&d));

    // A client without stream credit, then one whose socket takes nothing.
    let (_rt, mut d) = start(&|c| c.write_timeout = short);
    let h = Arc::new(reply);
    d.wire.io.frame(4, 0, 0, &[0, 4, 0, 0, 0, 0]);
    d.wire.io.frame(1, 5, 1, GET);
    pump(&mut d, &h, |d| d.queued_data() == CHUNK);
    d.turn(&mut cx(), 4999, &h).unwrap();
    assert!(!reset(&d));
    assert_eq!(d.budget.output.load(Relaxed), CHUNK);
    d.turn(&mut cx(), 5000, &h).unwrap();
    assert!(reset(&d));
    assert_eq!(d.budget.output.load(Relaxed), 0);
    assert!(d.wire.io.frames().iter().all(|f| f.0 != 0));
    d.wire.io.write = 0;
    d.wire.io.frame(6, 0, 0, &[0; 8]);
    d.turn(&mut cx(), 5000, &h).unwrap();
    d.turn(&mut cx(), 9999, &h).unwrap();
    assert_eq!(d.turn(&mut cx(), 10000, &h), Err(FULL));
}

#[test]
fn one_byte_before_each_write_deadline_does_not_hold_a_connection() {
    for bounded in [true, false] {
        let (_rt, mut d) = setup();
        let mut config = crate::ServerConfig::default();
        if !bounded {
            config.min_response_rate = None;
        }
        d.configure(&config);
        let h = Arc::new(reply);
        d.turn(&mut cx(), 0, &h).unwrap();
        d.wire.io.frame(4, 1, 0, &[]);
        d.wire.io.frame(1, 5, 1, GET);
        d.wire.io.write = 0;
        pump(&mut d, &h, |d| d.wire.pending() != 0);
        d.wire.io.write = 1;
        let before = d.wire.pending();
        d.turn(&mut cx(), 29_000, &h).unwrap();
        assert_eq!(d.wire.pending(), before - 1);
        d.wire.io.write = 0;
        d.turn(&mut cx(), 29_999, &h).unwrap();
        // The byte renews only the limit for each write, not the rate.
        if bounded {
            assert_eq!(d.turn(&mut cx(), 30_000, &h), Err(FULL));
        } else {
            d.turn(&mut cx(), 58_999, &h).unwrap();
            assert_eq!(d.turn(&mut cx(), 59_000, &h), Err(FULL));
        }
    }
}

pub(crate) fn model_burst(
    name: &str,
    spent: usize,
) -> impl ExactSizeIterator<Item = (u8, u32, &'static [u8])> {
    let (limit, ty, id, body): (_, _, u32, &'static [u8]) = match name {
        "FloodPing" => (16, 6, 0, &[0; 8]),
        "FloodSettings" => (8, 4, 0, &[]),
        "FloodReset" => (64, 3, 1, &[0; 4]),
        "FloodEmpty" => (4096, 0, 1, &[]),
        "FloodRefused" => (64, 1, 201, GET),
        _ => panic!("not a model burst"),
    };
    (spent..limit + 1).map(move |i| (ty, if ty == 1 { id + 2 * i as u32 } else { id }, body))
}

#[test]
fn system_model_http2() {
    // Everything owed has to go out in one drain, in this order.
    fn drain(d: &mut Driver<Socket>, now: u64, owed: &mut Vec<u8>, away: usize) {
        let h = Arc::new(hang);
        d.wire.io.write = PAGE;
        // One turn writes up to 32 frames, and nothing else is owed here.
        d.turn(&mut cx(), now, &h).unwrap();
        assert!(d.wire.controls.is_empty() && d.wire.pending() == 0);
        let frames = d.wire.io.frames();
        let sent: Vec<_> = frames
            .iter()
            .filter(|f| f.0 == 3 || matches!(f.0, 4 | 6) && f.1 == 1)
            .map(|f| f.0)
            .collect();
        assert_eq!(sent, *owed);
        assert_eq!(frames.iter().filter(|f| f.0 == 7).count(), away);
        owed.clear();
        d.wire.io.out.clear();
    }
    for path in include_str!("../../../../scripts/models/Http2.trace")
        .trim()
        .split("\n\n")
    {
        let (rt, mut d) = setup();
        let h = Arc::new(hang);
        let mut now = 0;
        let mut owed = vec![4]; // The initial SETTINGS acknowledgement.
        let mut drained = false;
        // Connection credit sent back, apart from the first enlargement of the window.
        let mut refunded = 0;
        let mut expected = 0;
        let credit = |d: &Driver<Socket>| -> u32 {
            let frames = d.wire.io.frames();
            let updates = frames.iter().filter(|f| (f.0, f.2) == (8, 0));
            updates
                .map(|f| u32::from_be_bytes(f.3.try_into().unwrap()))
                .sum()
        };
        // The initial SETTINGS paid as well.
        let (mut pings, mut settings) = (0, 1);
        let stop = CancellationToken::new();
        d.wire.io.write = 0;
        d.turn(&mut cx(), now, &h).unwrap();
        for line in path.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [op, stream, phase, conn, _, _, refund, replies, away] = fields[..] else {
                panic!("{line}")
            };
            // Expand the model's single token to the native burst at one instant.
            let mut flood = |spent| {
                let frames = model_burst(op, spent);
                let last = frames.len() - 1;
                for (i, (ty, id, body)) in frames.enumerate() {
                    d.wire.io.frame(ty, if ty == 1 { 4 } else { 0 }, id, body);
                    let turn = d.turn(&mut cx(), now, &h);
                    if i == last {
                        assert_eq!(turn, Err(FULL), "{line}");
                    } else {
                        turn.unwrap();
                    }
                }
                assert_eq!(phase, "Closed");
            };
            match op {
                "Ping" | "Settings" => {
                    let (ty, body): (_, &[u8]) = if op == "Ping" {
                        pings += 1;
                        (6, &[0; 8])
                    } else {
                        settings += 1;
                        (4, &[])
                    };
                    owed.push(ty);
                    d.wire.io.frame(ty, 0, 0, body);
                    d.turn(&mut cx(), now, &h).unwrap();
                    if !drained {
                        assert_eq!(d.wire.controls.len(), owed.len());
                    }
                }
                "Pong" => {
                    pings += 1;
                    d.wire.io.frame(6, 1, 0, &[0; 8]);
                    d.turn(&mut cx(), now, &h).unwrap();
                }
                "Ack" => {
                    drain(&mut d, now, &mut owed, 0);
                    drained = true;
                    assert!(d.wire.codec.awaiting_ack());
                    d.wire.io.frame(4, 1, 0, &[]);
                    d.turn(&mut cx(), now, &h).unwrap();
                    assert!(!d.wire.codec.awaiting_ack());
                }
                "Refill" => now += 1000,
                "Turn" => (),
                // One production turn can drain both modeled writes.
                "Write" if replies == "0" => {
                    drain(&mut d, now, &mut owed, away.parse().unwrap());
                    drained = true;
                }
                "Write" => (),
                "FloodPing" => flood(pings),
                "FloodSettings" => flood(settings),
                "FloodReset" | "FloodEmpty" | "FloodRefused" => flood(1),
                "FloodQueue" => {
                    // Both kinds at their own rate still fill the 128 places.
                    let end = 'full: loop {
                        now += 1000;
                        for i in 0..20 {
                            if i < 14 {
                                d.wire.io.frame(6, 0, 0, &[0; 8]);
                            } else {
                                d.wire.io.frame(4, 0, 0, &[]);
                            }
                            if let Err(e) = d.turn(&mut cx(), now, &h) {
                                break 'full e;
                            }
                        }
                    };
                    assert_eq!((end, d.wire.controls.len()), (FULL, 128));
                    assert!(now < 10_000, "a deadline ended it");
                }
                "Block" => d.wire.io.write = 0,
                "Expire" => {
                    // Another crate includes this file, and the type is non-exhaustive.
                    let mut config = ServeConfig::default();
                    config.connection.write_timeout = Duration::from_secs(5);
                    d.configure(&config.connection);
                    d.turn(&mut cx(), 4999, &h).unwrap();
                    assert_eq!(d.turn(&mut cx(), 5000, &h), Err(FULL));
                    assert_eq!(phase, "Closed");
                }
                "Open" => d.wire.io.frame(1, 4, 1, GET),
                "Second" => {
                    // The other 99 places of the native limit.
                    for id in (3..200).step_by(2) {
                        d.wire.io.frame(1, 4, id, GET);
                    }
                    pump(&mut d, &h, |d| d.tasks.len() == 100);
                }
                "Overflow" => {
                    d.wire.io.write = 0;
                    d.wire.io.frame(1, 4, 201, GET);
                    d.turn(&mut cx(), now, &h).unwrap();
                    assert_eq!(d.tasks.len(), 100);
                    owed.push(3);
                }
                "Data" => d.wire.io.frame(0, 0, 1, &[42]),
                "Empty" => d.wire.io.frame(0, 0, 1, &[]),
                "Reset" => {
                    d.wire.io.frame(3, 0, 1, &[0; 4]);
                    d.wire.io.write = PAGE;
                    d.turn(&mut cx(), now, &h).unwrap();
                    assert_eq!(stream, "Reset");
                    assert!(d.tasks.is_empty());
                    refunded = credit(&d) - (MIB as u32 - 65535);
                    d.wire.io.out.clear();
                }
                "LateData" => {
                    d.wire.io.frame(0, 0, 1, &[42]);
                    expected = refund.parse().unwrap();
                }
                "Grant" => {
                    // Unread bytes of the reset stream come back with the late ones.
                    d.turn(&mut cx(), now, &h).unwrap();
                    assert_eq!((conn, refund), ("2", "0"));
                    assert_eq!(refunded + credit(&d), expected);
                }
                "Refuse" => {
                    let budget = d.budget.clone();
                    let _full = budget
                        .reserve(16 * MIB - budget.used.load(Relaxed), false)
                        .unwrap();
                    d.wire.io.frame(1, 5, 1, GET);
                    d.turn(&mut cx(), now, &h).unwrap();
                    owed.push(3);
                }
                "Shutdown" => {
                    stop.cancel();
                }
                "Finish" => {
                    d.wire.io.write = PAGE;
                    let run = d.run(Clock::default(), stop, ServeConfig::default(), h.clone());
                    assert_eq!(
                        rt.block_on(ritsu::time::timeout(Duration::from_secs(5), run))
                            .unwrap(),
                        (Ok(()), 0)
                    );
                    assert_eq!(phase, "Closed");
                    break;
                }
                _ => panic!("{line}"),
            }
        }
    }
}

#[test]
fn a_stopped_connection_closes_once_it_is_empty() {
    let (rt, mut d) = setup();
    let budget = d.budget.clone();
    let left = 16 * MIB - budget.used.load(Relaxed);
    let _full = budget.reserve(left, false).unwrap();
    // Refused before the peer knows our limits, so GOAWAY and no shutdown.
    d.wire.io.frame(1, 5, 1, GET);
    let stop = CancellationToken::new();
    let run = d.run(
        Clock::default(),
        stop,
        ServeConfig::default(),
        Arc::new(hang),
    );
    let run = ritsu::time::timeout(Duration::from_secs(5), run);
    assert_eq!(rt.block_on(run).expect("still open"), (Ok(()), 0));
}

/// A socket that the test feeds and reads while the connection runs.
#[derive(Clone, Default)]
struct Peer(Arc<std::sync::Mutex<Socket>>);
impl ritsu::io::PollRead for Peer {
    fn poll_read(
        &mut self,
        s: &mut ritsu::io::PollState,
        cx: &mut std::task::Context<'_>,
        dst: &mut [u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.0.lock().unwrap().poll_read(s, cx, dst)
    }
}
impl ritsu::io::PollWrite for Peer {
    fn poll_write(
        &mut self,
        s: &mut ritsu::io::PollState,
        cx: &mut std::task::Context<'_>,
        src: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.0.lock().unwrap().poll_write(s, cx, src)
    }
    fn poll_write_vectored(
        &mut self,
        s: &mut ritsu::io::PollState,
        cx: &mut std::task::Context<'_>,
        v: &[std::io::IoSlice<'_>],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.0.lock().unwrap().poll_write_vectored(s, cx, v)
    }
    fn poll_close_write(
        &mut self,
        s: &mut ritsu::io::PollState,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.0.lock().unwrap().poll_close_write(s, cx)
    }
}
impl Peer {
    fn send(&self, ty: u8, flags: u8, id: u32, data: &[u8]) {
        self.0.lock().unwrap().frame(ty, flags, id, data);
    }
    /// The frames of one type that the server has written: stream and payload.
    fn got(&self, ty: u8) -> Vec<(u32, Vec<u8>)> {
        let socket = self.0.lock().unwrap();
        let frames = socket.frames().into_iter().filter(|f| f.0 == ty);
        frames.map(|f| (f.2, f.3.to_vec())).collect()
    }
    fn cuts(&self) -> Vec<u32> {
        let cuts = self.got(7).into_iter();
        cuts.map(|(_, b)| u32::from_be_bytes(b[..4].try_into().unwrap()))
            .collect()
    }
}

const AGE: u64 = 5_000;
fn aged() -> ServeConfig {
    let mut config = ServeConfig::default();
    config.connection.max_connection_age = Duration::from_millis(AGE);
    config
}

#[test]
fn an_old_connection_serves_what_crossed_its_notice_and_then_closes() {
    let rt = test_runtime(256);
    let peer = Peer::default();
    peer.send(4, 0, 0, &[]);
    peer.send(1, 5, 1, GET);
    let d = Driver::new(peer.clone(), rt.spawner(), Arc::default(), 1).unwrap();
    let gate = CancellationToken::new();
    let opened = gate.clone();
    let h = Arc::new(move |x: Endpoint| {
        let gate = gate.clone();
        async move {
            gate.cancelled().await;
            ok(x).await
        }
    });
    let clock = Clock::default();
    let mut run = std::pin::pin!(d.run(clock.clone(), CancellationToken::new(), aged(), h));
    let mut turns = || {
        for _ in 0..8 {
            assert!(run.as_mut().poll(&mut cx()).is_pending());
        }
    };
    turns();
    peer.send(4, 1, 0, &[]);
    clock.advance(AGE - 1);
    turns();
    assert!(peer.cuts().is_empty());
    clock.advance(1);
    turns();
    assert_eq!(peer.cuts(), [0x7fff_ffff]);
    let (_, ping) = peer.got(6).pop().unwrap();
    // A request that left before the notice arrived, then the reply to the PING.
    peer.send(1, 5, 3, GET);
    peer.send(6, 1, 0, &ping);
    turns();
    assert_eq!(peer.cuts(), [0x7fff_ffff, 3]);
    peer.send(1, 5, 5, GET);
    turns();
    assert_eq!(peer.got(3), []);
    opened.cancel();
    let run = ritsu::time::timeout(Duration::from_secs(5), run);
    assert_eq!(rt.block_on(run).unwrap(), (Ok(()), 0));
    let mut heads: Vec<u32> = peer.got(1).into_iter().map(|f| f.0).collect();
    heads.sort_unstable();
    assert_eq!(heads, [1, 3]);
}

/// A client that never answers the PING and keeps sending whatever might extend the
/// connection: requests, resets, pings, settings and window updates.
#[test]
fn a_client_cannot_postpone_the_end_of_an_old_connection() {
    let rt = test_runtime(256);
    let peer = Peer::default();
    peer.send(4, 0, 0, &[]);
    peer.send(1, 5, 1, GET);
    let d = Driver::new(peer.clone(), rt.spawner(), Arc::default(), 1).unwrap();
    let clock = Clock::default();
    let mut run = std::pin::pin!(d.run(
        clock.clone(),
        CancellationToken::new(),
        aged(),
        Arc::new(hang),
    ));
    let (mut now, mut next, mut last) = (0, 3u32, None);
    // The age, the longest round trip and the stream age of what crossed the notice.
    let end = AGE + 10_000 + 300_000;
    while now < end {
        if now == 1_000 {
            peer.send(4, 1, 0, &[]);
        }
        peer.send(1, 5, next, GET);
        peer.send(3, 0, next, &8u32.to_be_bytes());
        next += 2;
        peer.send(1, 5, next, GET);
        next += 2;
        peer.send(6, 0, 0, &[7; 8]);
        peer.send(4, 0, 0, &[]);
        peer.send(8, 0, 0, &1000u32.to_be_bytes());
        peer.send(8, 0, 1, &1000u32.to_be_bytes());
        for _ in 0..16 {
            assert!(run.as_mut().poll(&mut cx()).is_pending(), "closed at {now}");
        }
        let cuts = peer.cuts();
        if now < AGE {
            assert!(cuts.is_empty(), "at {now}: {cuts:?}");
        } else if now < AGE + 10_000 {
            assert_eq!(cuts, [0x7fff_ffff], "at {now}");
        } else {
            assert_eq!(cuts.len(), 2, "at {now}");
            // No later request changes the final cut.
            assert_eq!(*last.get_or_insert(cuts[1]), cuts[1]);
        }
        // Few enough streams to stay under the limit of 100 while they are young.
        let step = if now < AGE + 10_000 { 1_000 } else { 50_000 };
        now += step;
        clock.advance(step);
    }
    assert_eq!(now, end);
    // Every admitted stream has reached its age. The joins need the worker, not the clock.
    let run = ritsu::time::timeout(Duration::from_secs(5), run);
    assert_eq!(rt.block_on(run).unwrap(), (Ok(()), 0));
    let last = last.unwrap();
    assert!(peer.got(1).iter().all(|f| f.0 <= last));
    assert!(peer.got(3).iter().all(|f| f.0 <= last));
}
