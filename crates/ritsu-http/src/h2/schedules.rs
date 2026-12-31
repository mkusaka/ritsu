use super::{cx, driver::Driver, mail::*, rng, Error, Socket, PAGE};
use crate::{Response, ServeConfig};
use ritsu::{coop::yield_now, sim::Clock, sync::CancellationToken, Runtime};
use ritsu_http_proto::{Headers, Status};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

const GET: &[u8] = b"\x82\x86\x84\x01\x01x";
const N: usize = 12;

#[derive(Default)]
struct Counts {
    started: AtomicUsize,
    ended: AtomicUsize,
    eof: AtomicUsize,
}
struct Guard(Arc<Counts>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.ended.fetch_add(1, Relaxed);
    }
}

// Keep the driver and children on one worker. Randomize when the owner gives
// the children a turn, then use only actual wakes with virtual time frozen.
async fn schedule(seed: u64, spawner: ritsu::runtime::Spawner) {
    let mut rng = rng::Rng::new(seed);
    let clock = Clock::default();
    let counts = Arc::new(Counts::default());
    let c = counts.clone();
    let handler = Arc::new(move |mut x: Endpoint| {
        c.started.fetch_add(1, Relaxed);
        let guard = Guard(c.clone());
        async move {
            let mut body = Vec::new();
            let mut buf = [0; 31];
            loop {
                let n = x.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&buf[..n]);
                yield_now().await;
            }
            guard.0.eof.fetch_add(1, Relaxed);
            x.respond(Response::new(Status::OK).body(body), Headers::new())
                .await
        }
    });
    let server = Arc::new(Server::default());
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    let mut d = Driver::new(&mut io, spawner, server.clone(), seed).unwrap();
    let budget = d.budget.clone();
    let base = budget.used.load(Relaxed);
    let mut expected = vec![None; N];
    for i in 0..N {
        d.wire.io.frame(1, 4, 2 * i as u32 + 1, GET);
    }
    let mut order: Vec<_> = (0..N).collect();
    let fatal = rng.chance(25);
    let drop_owner = !fatal && rng.chance(20);
    let shutdown = 10 + rng.below(80);
    for turn in 0..256 {
        let admitted = d.tasks.len() == N;
        let socket = &mut d.wire.io;
        socket.read = if rng.chance(20) { 0 } else { 1 + rng.below(64) };
        socket.write = if rng.chance(40) { 0 } else { 1 + rng.below(47) };
        socket.flush = rng.chance(60);
        if admitted && !order.is_empty() && rng.chance(60) {
            let i = order.swap_remove(rng.below(order.len()));
            let id = 2 * i as u32 + 1;
            let data = vec![id as u8; 1 + rng.below(127)];
            socket.frame(0, 0, id, &data);
            if i != 0 && rng.chance(30) {
                socket.frame(3, 0, id, &8u32.to_be_bytes());
            } else {
                socket.frame(0, 1, id, &[]);
                expected[i] = Some(data);
            }
        }
        clock.advance(rng.below(8) as u64);
        d.turn(&mut cx(), clock.now(), &handler).unwrap();
        assert!(d.frames <= 32 && d.wire.controls.len() <= 128);
        assert!(d.tasks.len() <= N && d.queued_data() <= N * CHUNK);
        assert!(budget.output.load(Relaxed) <= MIB && budget.used.load(Relaxed) <= 16 * MIB);
        assert!(d.wire.pending() <= PAGE + 9);
        if rng.chance(50) {
            yield_now().await;
        }
        if turn >= shutdown
            && order.is_empty()
            && (!fatal || (d.wire.io.input.is_empty() && d.wire.pos == d.wire.end))
        {
            break;
        }
    }
    assert!(order.is_empty());
    assert_eq!(d.tasks.len(), N);
    let stop = CancellationToken::new();
    if fatal {
        assert!(d.wire.io.input.is_empty() && d.wire.pos == d.wire.end);
        d.wire.io.frame(0, 0, 0, &[]);
        d.wire.io.frame(1, 5, 99, GET);
        d.wire.io.read = 9;
    } else {
        d.wire.io.read = PAGE;
        stop.cancel();
    }
    d.wire.io.write = PAGE + 9;
    d.wire.io.flush = true;
    let mut run = Box::pin(d.run(clock, stop, ServeConfig::default(), handler));
    if drop_owner {
        use std::future::Future;
        assert!(run.as_mut().poll(&mut cx()).is_pending());
        drop(run);
        while budget.used.load(Relaxed) != base {
            yield_now().await;
        }
    } else {
        let result = run.await;
        if fatal {
            assert_eq!(result, (Err(Error::Protocol), 0));
            // Nothing after the error starts a request, and nothing is left unread at the close.
            assert!(counts.started.load(Relaxed) <= N);
            assert!(io.ended && io.input.is_empty());
            let frames = io.frames();
            assert_eq!(frames.last().unwrap().0, 7);
            assert_eq!(frames.iter().filter(|f| f.0 == 7).count(), 1);
        } else {
            assert_eq!(result, (Ok(()), 0));
            let frames = io.frames();
            assert_eq!(frames.iter().filter(|f| f.0 == 7).count(), 1);
            assert_eq!(counts.eof.load(Relaxed), expected.iter().flatten().count());
            for (i, want) in expected.iter().enumerate() {
                let mut ends = 0;
                let mut body = Vec::new();
                for &(ty, flags, id, b) in &frames {
                    if id != 2 * i as u32 + 1 || ty == 8 {
                        continue;
                    }
                    assert!(want.is_some() && ends == 0 && ty <= 1);
                    if ty == 0 {
                        body.extend_from_slice(b);
                    }
                    ends += flags & 1;
                }
                assert_eq!(ends, u8::from(want.is_some()));
                assert_eq!(body, want.as_deref().unwrap_or_default());
            }
        }
    }
    assert_eq!(counts.started.load(Relaxed), counts.ended.load(Relaxed));
    assert_eq!(budget.output.load(Relaxed), 0);
    assert_eq!(budget.used.load(Relaxed), base);
    drop(budget);
    assert_eq!(server.0.load(Relaxed), 0);
}

#[derive(Default)]
struct Probe {
    wakes: AtomicUsize,
    enroll: AtomicUsize,
    withdraw: AtomicUsize,
    receipts: AtomicUsize,
}
impl std::task::Wake for Probe {
    fn wake(self: Arc<Self>) {
        self.wakes.fetch_add(1, Relaxed);
    }
}
struct Alarm<'a>(&'a Probe);
impl Drop for Alarm<'_> {
    fn drop(&mut self) {
        self.0.withdraw.fetch_add(1, Relaxed);
    }
}
impl super::driver::Millis for Arc<Probe> {
    fn ticks(&self) -> u64 {
        0
    }
    fn until(&self, _: u64) -> impl std::future::Future + Send {
        let mut alarm = None;
        std::future::poll_fn(move |_| {
            // Count refreshes too: each real Timer poll touches the store.
            self.enroll.fetch_add(1, Relaxed);
            alarm.get_or_insert_with(|| Alarm(self));
            std::task::Poll::<()>::Pending
        })
    }
}

async fn count(n: usize, spawner: ritsu::runtime::Spawner) -> (usize, usize, usize) {
    use std::{
        future::Future,
        task::{Context, Waker},
    };
    let probe = Arc::new(Probe::default());
    let waker = Waker::from(probe.clone());
    let p = probe.clone();
    let handler = Arc::new(move |mut x: Endpoint| {
        let p = p.clone();
        async move {
            assert_eq!(x.read(&mut [0]).await?, 0);
            x.started = true;
            let head = block(Some((Status::OK, Some(64))), &Headers::new())?;
            x.send(true, false, &head).await?;
            x.send(false, false, &[1; 64]).await?;
            x.send(false, true, &[]).await?;
            p.receipts.fetch_add(1, Relaxed);
            Ok(())
        }
    });
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    let mut d = Driver::new(&mut io, spawner, Arc::new(Server::default()), 0).unwrap();
    d.turn(&mut cx(), 0, &handler).unwrap();
    let budget = d.budget.clone();
    let base = budget.used.load(Relaxed);
    d.wire.io.pause_read = true;
    for i in 0..n {
        d.wire.io.frame(1, 5, 2 * i as u32 + 1, GET);
    }
    let config = ServeConfig::default();
    let abort = config.abort.clone();
    let mut run = std::pin::pin!(d.run(probe.clone(), CancellationToken::new(), config, handler));
    assert!(run
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    eprintln!(
        "driver future bytes={}",
        std::mem::size_of_val(run.as_ref().get_ref())
    );
    assert_eq!(probe.enroll.load(Relaxed), 1);
    assert_eq!(budget.cancel_checks.load(Relaxed), 1);
    let mut polls = 0;
    let mut own = 0;
    waker.wake_by_ref(); // input
    let mut seen = 0;
    // One worker: only the driver can call its waker during its poll.
    // Coalesce all calls between polls, yielding to children in between.
    for _ in 0..1000 {
        let wakes = probe.wakes.load(Relaxed);
        if seen != wakes {
            seen = wakes;
            polls += 1;
            assert!(run
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            own += probe.wakes.load(Relaxed) - seen;
        } else if probe.receipts.load(Relaxed) == n && budget.used.load(Relaxed) == base {
            break;
        }
        yield_now().await;
    }
    assert_eq!(probe.receipts.load(Relaxed), n);
    assert_eq!(budget.used.load(Relaxed), base);
    assert_eq!(seen, probe.wakes.load(Relaxed));
    let enroll = probe.enroll.load(Relaxed) - 1;
    let withdraw = probe.withdraw.load(Relaxed);
    let cancel_polls = 2 * (budget.cancel_checks.load(Relaxed) - 1);
    eprintln!("streams={n} polls={polls} wakes={seen} self={own} mailbox_locks={} enroll={enroll} withdraw={withdraw} cancel_polls={cancel_polls}", budget.locks.load(Relaxed));
    assert_eq!(cancel_polls, 0);
    assert_eq!(enroll, withdraw);

    // After the idle-to-idle count, a different task takes over the wait.
    let next = Arc::new(Probe::default());
    let replacement = Waker::from(next.clone());
    assert!(run
        .as_mut()
        .poll(&mut Context::from_waker(&replacement))
        .is_pending());
    abort.cancel();
    assert_eq!(next.wakes.load(Relaxed), 1);
    assert_eq!(probe.wakes.load(Relaxed), seen);
    (polls, own, enroll)
}

#[test]
fn driver_poll_counts() {
    let rt = Runtime::new(1, 256).unwrap();
    let [serial, burst] = [1, 100].map(|n| {
        let task = rt.spawn(count(n, rt.spawner())).unwrap();
        rt.block_on(task).unwrap()
    });
    assert_eq!(serial, (3, 0, 0));
    assert!((50..=105).contains(&burst.0));
    assert_eq!(burst.2, 0);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum After {
    Return,
    Abort,
    Busy,
    Read,
}

#[test]
fn peer_close_after_terminal_write_preserves_only_flushed_reply() {
    let rt = Runtime::new(1, 16).unwrap();
    let spawn = rt.spawner();
    let task = rt
        .spawn(async move {
            for (flush, after) in [
                (false, After::Return),
                (true, After::Return),
                (true, After::Abort),
                (true, After::Busy),
                (true, After::Read),
            ] {
                let counted = Arc::new(AtomicUsize::new(0));
                let replies = counted.clone();
                // Only a busy handler may use up the limit. The others would hang the test.
                let mut config = ServeConfig::default();
                let abort = config.abort.clone();
                config.cleanup =
                    Duration::from_millis(if after == After::Busy { 250 } else { 60_000 });
                let handler = Arc::new(move |mut x: Endpoint| {
                    let replies = replies.clone();
                    let abort = abort.clone();
                    async move {
                        x.respond(
                            Response::new(Status::OK).body(b"reply".to_vec()),
                            Headers::new(),
                        )
                        .await?;
                        replies.fetch_add(1, Relaxed);
                        match after {
                            After::Return => (),
                            After::Abort => {
                                abort.cancel();
                                std::future::pending().await
                            }
                            After::Busy => std::future::pending().await,
                            // The rest of the upload can never arrive.
                            After::Read => assert_eq!(x.read(&mut [0]).await, Err(())),
                        }
                        Ok(())
                    }
                });
                let mut io = Socket::default();
                io.frame(4, 0, 0, &[]);
                io.frame(1, if after == After::Read { 4 } else { 5 }, 1, GET);
                let mut d =
                    Driver::new(&mut io, spawn.clone(), Arc::new(Server::default()), 1).unwrap();
                d.turn(&mut cx(), 0, &handler).unwrap();
                d.wire.io.flush = flush;
                let terminal_data = (0, 1, 1, &b"reply"[..]);
                for _ in 0..32 {
                    yield_now().await;
                    d.turn(&mut cx(), 0, &handler).unwrap();
                    if d.wire.io.frames().last() == Some(&terminal_data) {
                        break;
                    }
                }
                assert_eq!(d.wire.io.frames().last(), Some(&terminal_data));
                assert_eq!(d.wire.io.flushed_bytes == d.wire.io.out.len(), flush);
                assert_eq!(counted.load(Relaxed), 0);

                // One worker: let EOF reach the driver before the notified handler can repoll.
                d.wire.io.ended = true;
                let result = d
                    .run(Clock::default(), CancellationToken::new(), config, handler)
                    .await;
                let expected = if flush { Ok(()) } else { Err(Error::Cancel) };
                assert_eq!(result, (expected, 0), "{after:?}");
                let replies = counted.load(Relaxed);
                eprintln!(
                    "terminal DATA written, flushed={flush}, peer EOF, handler replies={replies}, then {after:?}"
                );
                assert_eq!(replies, usize::from(flush), "published terminal receipt");
            }
        })
        .unwrap();
    rt.block_on(ritsu::time::timeout(Duration::from_secs(5), task))
        .unwrap()
        .unwrap();
}

#[test]
fn seeded_driver_schedules() {
    let rt = Runtime::new(1, 64).unwrap();
    for seed in 1..=48 {
        eprintln!("HTTP/2 schedule seed={seed}");
        let task = rt.spawn(schedule(seed, rt.spawner())).unwrap();
        rt.block_on(ritsu::time::timeout(Duration::from_secs(5), task))
            .unwrap()
            .unwrap();
    }
}
