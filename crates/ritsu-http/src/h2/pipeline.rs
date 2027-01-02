use super::*;
use std::task::Poll;

// Hand the exchange back to the test so every poll and driver turn is explicit.
fn replay(window: u32) -> (Runtime, Driver<Socket>, Endpoint, Arc<Server>) {
    let rt = test_runtime(16);
    let server = Arc::new(Server::default());
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[&[0, 4][..], &window.to_be_bytes()].concat());
    io.frame(8, 0, 0, &(MIB as u32).to_be_bytes());
    io.frame(1, 5, 1, GET);
    let mut d = Driver::new(io, rt.spawner(), server.clone(), 1).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    d.wire.io.writes = 0;
    d.wire.io.out.clear();
    (rt, d, rx.try_recv().unwrap(), server)
}

fn accept(x: &mut Endpoint) {
    x.started = true;
    for (headers, data) in [(true, &b"\x88"[..]), (false, &b"hello"[..])] {
        assert_eq!(
            std::pin::pin!(x.send(headers, false, data)).poll(&mut cx()),
            Poll::Ready(Ok(()))
        );
    }
}

#[test]
fn interim_response_still_needs_a_final_reply_on_return() {
    for selected in [false, true] {
        let (rt, mut d, x, server) = replay(0);
        let h = Arc::new(hang);
        rt.block_on(x.send(true, false, b"\x08\x03100")).unwrap();
        if selected {
            d.turn(&mut cx(), 0, &h).unwrap();
        }
        drop(x);
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(
            d.wire.io.frames(),
            [(1, 4, 1, &b"\x08\x03100"[..]), (1, 5, 1, b"\x8e")]
        );
        assert_eq!(d.budget.used.load(Relaxed), BASE);
        drop(d);
        assert_eq!(server.0.load(Relaxed), 0);
    }
}

#[test]
fn unread_upload_is_an_error_after_the_response_not_an_end() {
    for (more, unread) in [(true, false), (false, true), (false, false)] {
        let (rt, mut d) = setup();
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x: Endpoint| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        d.wire.io.frame(1, 4, 1, GET);
        d.wire.io.frame(0, u8::from(!more), 1, b"body");
        d.turn(&mut cx(), 0, &h).unwrap();
        join(&rt, &mut d);
        let mut x = rx.try_recv().unwrap();
        if !unread {
            assert_eq!(rt.block_on(x.read(&mut [0; 8])), Ok(4));
        }
        {
            let mut reply = std::pin::pin!(x.respond(Response::new(Status::OK), Headers::new()));
            assert!(reply.as_mut().poll(&mut cx()).is_pending());
            d.turn(&mut cx(), 0, &h).unwrap();
            assert_eq!(reply.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
        }
        // Only a body that was read to its end has one.
        let lost = more || unread;
        assert_eq!(
            std::pin::pin!(x.read(&mut [0; 8])).poll(&mut cx()),
            Poll::Ready(if lost { Err(()) } else { Ok(0) })
        );
        assert_eq!(
            std::pin::pin!(x.read_chunk()).poll(&mut cx()),
            Poll::Ready(if lost { Err(()) } else { Ok(vec![]) })
        );
    }
}

#[test]
fn output_released_before_the_wait_is_not_missed() {
    let (_rt, mut d, mut x, _) = replay(0);
    x.started = true;
    let full = d.budget.reserve(MIB, true).unwrap();
    let mut head = std::pin::pin!(x.send(true, false, b"\x88"));
    assert!(head.as_mut().poll(&mut cx()).is_pending());
    drop(full);
    // No other stream is left to start the turn that looks for space.
    assert!(std::pin::pin!(d.budget.ready.notified())
        .poll(&mut cx())
        .is_ready());
    d.turn(&mut cx(), 0, &Arc::new(hang)).unwrap();
    assert_eq!(head.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
}

#[test]
fn trickled_credit_does_not_restart_the_rate_deadline_with_each_piece() {
    let (_rt, mut d, mut x, _) = replay(0);
    accept(&mut x);
    let h = Arc::new(hang);
    d.wire.io.frame(4, 1, 0, &[]);
    let mut now = 0;
    loop {
        while d.turn(&mut cx(), now, &h).unwrap() {}
        // Always leave a piece ready, so that only the peer holds the stream up.
        let sent = std::pin::pin!(x.send(false, false, b"hello")).poll(&mut cx());
        if sent == Poll::Ready(Err(())) {
            break;
        }
        assert_eq!(sent, Poll::Ready(Ok(())));
        assert!(now < 58000, "5 bytes in 29 s kept the stream alive");
        now += 29000;
        d.wire.io.frame(8, 0, 1, &5u32.to_be_bytes());
    }
    assert!(d
        .wire
        .io
        .frames()
        .contains(&(3, 0, 1, &8u32.to_be_bytes()[..])));
}

#[test]
fn large_body_advances_beside_siblings_that_always_have_a_piece() {
    let (rt, mut d, first, _) = replay(MIB as u32);
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    let mut owners = vec![first];
    for id in (3..19).step_by(2) {
        d.wire.io.frame(1, 5, id, GET);
        d.turn(&mut cx(), 0, &h).unwrap();
        join(&rt, &mut d);
        owners.push(rx.try_recv().unwrap());
    }
    let mut producers = Vec::new();
    for (i, x) in owners.iter().enumerate() {
        let piece = vec![1; if i == 0 { PAGE } else { 64 }];
        producers.push(Box::pin(async move {
            while x.send(false, false, &piece).await.is_ok() {}
        }));
    }
    // Stop before the connection window ends.
    for _ in 0..30 {
        for p in &mut producers {
            assert!(p.as_mut().poll(&mut cx()).is_pending());
        }
        d.wire.io.out.clear();
        d.turn(&mut cx(), 0, &h).unwrap();
        let frames = d.wire.io.frames();
        assert!(frames.iter().any(|f| f.2 == 1 && f.3.len() == PAGE));
        assert!((3..19)
            .step_by(2)
            .all(|id| frames.iter().any(|f| f.2 == id)));
    }
}

// Admit n streams without a reply. Every row is one step after the last winner.
fn waiting(n: u32) -> (Runtime, Driver<Socket>, Vec<Endpoint>) {
    let (rt, mut d, first, _) = replay(MIB as u32);
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    let mut owners = vec![first];
    for i in 1..n {
        d.wire.io.frame(1, 5, 2 * i + 1, GET);
        d.turn(&mut cx(), 0, &h).unwrap();
        join(&rt, &mut d);
        owners.push(rx.try_recv().unwrap());
    }
    (rt, d, owners)
}

#[test]
fn a_small_batch_and_a_refill_cost_no_large_body_its_place() {
    let (_rt, mut d, owners) = waiting(4);
    let mut producers = Vec::new();
    for (i, x) in owners.iter().enumerate() {
        let piece = vec![1; if i == 0 { 64 } else { PAGE }];
        producers.push(Box::pin(async move {
            while x.send(false, false, &piece).await.is_ok() {}
        }));
    }
    for turn in 0..12 {
        for p in &mut producers {
            assert!(p.as_mut().poll(&mut cx()).is_pending());
        }
        d.wire.io.out.clear();
        d.turn(&mut cx(), 0, &Arc::new(hang)).unwrap();
        let frames = d.wire.io.frames();
        let pages = [3, 5, 7].map(|id| frames.iter().filter(|f| f.2 == id).count());
        // The first turn only fills the batch.
        assert!(turn == 0 || pages == [1; 3], "turn {turn}: {pages:?}");
    }
}

#[test]
fn a_reply_that_retires_in_a_turn_moves_no_sibling() {
    let (_rt, mut d, mut owners) = waiting(8);
    // Without its endpoint, this row gets the built-in 500 and leaves with the flush.
    drop(owners.remove(1));
    let mut producers = Vec::new();
    for x in &owners {
        producers.push(Box::pin(async move {
            while x.send(false, false, &[1; PAGE]).await.is_ok() {}
        }));
    }
    for p in &mut producers {
        assert!(p.as_mut().poll(&mut cx()).is_pending());
    }
    d.wire.io.out.clear();
    for _ in 0..4 {
        d.turn(&mut cx(), 0, &Arc::new(hang)).unwrap();
    }
    let order: Vec<_> = d.wire.io.frames().iter().map(|f| f.2).collect();
    assert_eq!(order[..8], [3, 5, 7, 9, 11, 13, 15, 1]);
}

#[test]
fn accepted_bytes_still_need_a_successful_flush() {
    for fail in [true, false] {
        let (_rt, mut d, mut x, server) = replay(5);
        accept(&mut x);
        let budget = d.budget.clone();
        let mut finish = Box::pin(x.send(false, true, &[]));
        assert!(finish.as_mut().poll(&mut cx()).is_pending());
        d.wire.io.write = 10;
        let h = Arc::new(hang);
        d.turn(&mut cx(), 0, &h).unwrap();
        assert!(finish.as_mut().poll(&mut cx()).is_pending());
        d.wire.io.write = PAGE;
        d.wire.io.fail_write = fail;
        d.wire.io.flush = false;
        if fail {
            assert_eq!(d.turn(&mut cx(), 0, &h), Err(Error::Cancel));
            drop(d);
            assert_eq!(finish.as_mut().poll(&mut cx()), Poll::Ready(Err(())));
        } else {
            d.turn(&mut cx(), 0, &h).unwrap();
            assert!(finish.as_mut().poll(&mut cx()).is_pending());
            d.wire.io.flush = true;
            d.turn(&mut cx(), 0, &h).unwrap();
            assert_eq!(finish.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
            assert_eq!(
                d.wire.io.frames(),
                [(1, 4, 1, &b"\x88"[..]), (0, 0, 1, b"hello"), (0, 1, 1, b"")]
            );
            drop(d);
        }
        drop(finish);
        drop(x);
        assert_eq!(budget.output.load(Relaxed), 0);
        drop(budget);
        assert_eq!(server.0.load(Relaxed), 0);
    }
}

#[test]
fn seeded_terminal_relock_after_reset_close_or_exit() {
    for seed in 0..36u32 {
        let gap = seed % 4;
        let cause = (seed / 4) % 3;
        let (rt, mut d, mut x, _) = replay(64);
        let address = d.stream_address(1);
        x.started = true;
        let bytes = seed.to_be_bytes();
        let mut old = std::pin::pin!(x.send(false, true, &bytes));
        assert!(old.as_mut().poll(&mut cx()).is_pending());
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x: Endpoint| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        // Queued, short write, accepted without flush, published before repoll.
        if gap != 0 {
            d.wire.io.write = if gap == 1 {
                1 + seed as usize % 12
            } else {
                PAGE
            };
            d.wire.io.flush = gap == 3;
            d.turn(&mut cx(), 0, &h).unwrap();
            assert_eq!(d.wire.pending() != 0, gap == 1);
            assert_eq!(x.mail.lock().slot.receipt(), Ok(gap == 3));
        }
        for _ in 0..seed / 12 {
            if gap != 3 {
                x.mail.changed.notify_one();
                assert!(old.as_mut().poll(&mut cx()).is_pending());
            }
        }
        match cause {
            0 => d.wire.io.frame(3, 0, 1, &8u32.to_be_bytes()),
            1 => {
                x.mail.close();
                x.mail.signal();
            }
            _ => {
                drop(d);
                assert_eq!(old.as_mut().poll(&mut cx()), Poll::Ready(Err(())));
                continue;
            }
        }
        d.wire.io.write = PAGE;
        d.wire.io.flush = true;
        d.turn(&mut cx(), 0, &h).unwrap();
        // A reset after retirement cannot retract an already published flush.
        let published = cause == 0 && gap == 3;
        assert_eq!(
            x.mail.lock().slot.receipt(),
            if published { Ok(true) } else { Err(()) },
            "seed {seed}"
        );
        if published {
            assert!(d.wire.io.frames().contains(&(0, 1, 1, &bytes[..])));
        } else {
            // Keep the old future alive through reuse of the driver's actual row.
            for id in (3..35).step_by(2) {
                d.wire.io.frame(1, 5, id, GET);
                d.turn(&mut cx(), 0, &h).unwrap();
                join(&rt, &mut d);
                let next = rx.try_recv().unwrap();
                let reused = d.stream_address(id) == address;
                assert!(!Arc::ptr_eq(&next.mail, &x.mail));
                let mut send = std::pin::pin!(next.send(true, true, b"\x88"));
                assert!(send.as_mut().poll(&mut cx()).is_pending());
                d.turn(&mut cx(), 0, &h).unwrap();
                assert_eq!(send.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
                if reused {
                    break;
                }
                assert!(id < 33, "no row reuse for seed {seed}");
            }
        }
        assert_eq!(
            old.as_mut().poll(&mut cx()),
            Poll::Ready(if published { Ok(()) } else { Err(()) }),
            "seed {seed}"
        );
    }
}

#[test]
fn close_between_last_write_and_flush_never_reports_success() {
    for cause in ["peer", "connection", "cancel", "drop"] {
        let (_rt, mut d, mut x, server) = replay(5);
        accept(&mut x);
        let mut finish = Box::pin(x.send(false, true, &[]));
        assert!(finish.as_mut().poll(&mut cx()).is_pending());
        d.wire.io.flush = false;
        let h = Arc::new(hang);
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.wire.pending(), 0);
        assert_eq!(d.wire.io.frames().last(), Some(&(0, 1, 1, &b""[..])));
        assert!(finish.as_mut().poll(&mut cx()).is_pending());
        d.wire.io.flush = true;
        if cause == "cancel" {
            drop(finish);
            d.turn(&mut cx(), 0, &h).unwrap();
            assert_eq!(x.mail.lock().slot.receipt(), Err(()));
            // Both halves ended at selection. Local cancellation has no live ID to reset.
            assert!(!d.wire.io.frames().iter().any(|f| f.0 == 3 && f.2 == 1));
            drop(d);
        } else {
            if cause == "peer" {
                d.wire.io.frame(3, 0, 1, &8u32.to_be_bytes());
                d.turn(&mut cx(), 0, &h).unwrap();
                assert_eq!(x.mail.lock().slot.receipt(), Err(()));
            } else if cause == "connection" {
                d.wire.io.frame(0, 0, 0, b"x");
                assert_eq!(d.turn(&mut cx(), 0, &h), Err(Error::Protocol));
            }
            drop(d);
            assert_eq!(finish.as_mut().poll(&mut cx()), Poll::Ready(Err(())));
            drop(finish);
        }
        drop(x);
        assert_eq!(server.0.load(Relaxed), 0);
    }
}

#[test]
fn abandon_or_reset_before_selection_reclaims_accepted_bytes() {
    for cause in ["write", "handler", "peer"] {
        let (_rt, mut d, mut x, server) = replay(0);
        accept(&mut x);
        assert_eq!(d.budget.output.load(Relaxed), 6);
        if cause == "write" {
            let mut blocked = Box::pin(x.send(false, false, b"more"));
            assert!(blocked.as_mut().poll(&mut cx()).is_pending());
            drop(blocked);
            assert_eq!(d.budget.output.load(Relaxed), 0);
        }
        let mut owner = Some(x);
        if cause == "handler" {
            drop(owner.take());
        } else if cause == "peer" {
            d.wire.io.frame(3, 0, 1, &8u32.to_be_bytes());
        }
        d.turn(&mut cx(), 0, &Arc::new(hang)).unwrap();
        assert_eq!(d.budget.output.load(Relaxed), 0);
        assert!(d.wire.io.frames().iter().all(|f| f.0 == 3));
        assert_eq!(d.wire.io.frames().len(), usize::from(cause != "peer"));
        if let Some(x) = owner {
            assert_eq!(
                std::pin::pin!(x.send(false, true, &[])).poll(&mut cx()),
                Poll::Ready(Err(()))
            );
        }
        drop(d);
        assert_eq!(server.0.load(Relaxed), 0);
    }
}

#[test]
fn dropping_finished_exchange_does_not_abort_handler() {
    let rt = Runtime::new(1, 16).unwrap();
    let server = Arc::new(Server::default());
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    let mut d = Driver::new(io, rt.spawner(), server.clone(), 1).unwrap();
    let gate = Arc::new(ritsu::sync::Notify::new());
    let release = gate.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        let gate = gate.clone();
        let tx = tx.clone();
        async move {
            ok(x).await?;
            tx.send(()).unwrap();
            gate.notified().await;
            Ok(())
        }
    });
    d.wire.io.frame(1, 5, 1, GET);
    pump(&mut d, &h, |_| rx.try_recv().is_ok());
    d.turn(&mut cx(), 0, &h).unwrap();
    release.notify_one();
    let (_, result) = rt.block_on(d.tasks.join_next()).unwrap();
    d.joined(result.unwrap());
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(d.budget.output.load(Relaxed), 0);
    assert_eq!(d.budget.used.load(Relaxed), BASE);
    drop(d);
    assert_eq!(server.0.load(Relaxed), 0);
}

#[test]
fn full_stream_waits_while_sibling_finishes_then_expires() {
    let (rt, mut d, mut x, server) = replay(0);
    accept(&mut x);
    let h = Arc::new(ok);
    d.wire.io.frame(4, 1, 0, &[]);
    d.turn(&mut cx(), 0, &h).unwrap();
    let piece = [7; CHUNK];
    for _ in 0..2 {
        assert_eq!(
            std::pin::pin!(x.send(false, false, &piece)).poll(&mut cx()),
            Poll::Ready(Ok(()))
        );
    }
    let mut blocked = Box::pin(x.send(false, false, &piece));
    assert!(blocked.as_mut().poll(&mut cx()).is_pending());
    assert_eq!(d.budget.output.load(Relaxed), 5 + 2 * CHUNK);
    d.wire.io.frame(1, 5, 3, GET);
    pump(&mut d, &h, |d| {
        d.wire.io.frames().iter().any(|f| f.2 == 3 && f.1 & 1 != 0)
    });
    join(&rt, &mut d);
    d.turn(&mut cx(), 29999, &h).unwrap();
    let wake = Arc::new(Wakes::default());
    let waker = wake.clone().into();
    assert!(blocked
        .as_mut()
        .poll(&mut std::task::Context::from_waker(&waker))
        .is_pending());
    d.turn(&mut cx(), 30000, &h).unwrap();
    assert_eq!(wake.0.load(Relaxed), 1);
    assert_eq!(blocked.as_mut().poll(&mut cx()), Poll::Ready(Err(())));
    assert!(d
        .wire
        .io
        .frames()
        .contains(&(3, 0, 1, &8u32.to_be_bytes()[..])));
    assert_eq!(d.budget.output.load(Relaxed), 0);
    drop(blocked);
    drop((x, d));
    assert_eq!(server.0.load(Relaxed), 0);
}

#[derive(Default)]
struct Wakes(AtomicUsize);
impl std::task::Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Relaxed);
    }
}

#[test]
#[allow(clippy::field_reassign_with_default)] // ServeConfig is non-exhaustive in the compatibility replay.
fn earlier_alarm_refreshes_the_waker_and_short_grace_preempts_it() {
    let (rt, mut d) = setup();
    d.wire.io.frame(1, 5, 1, GET);
    let clock = Clock::default();
    let stop = CancellationToken::new();
    let mut config = ServeConfig::default();
    config.grace = Duration::from_millis(7);
    let mut run = std::pin::pin!(d.run(clock.clone(), stop.clone(), config, Arc::new(hang)));
    assert!(run.as_mut().poll(&mut cx()).is_pending());
    clock.advance(500);
    let wakes = Arc::new(Wakes::default());
    let waker = std::task::Waker::from(wakes.clone());
    let mut cx = std::task::Context::from_waker(&waker);
    assert!(run.as_mut().poll(&mut cx).is_pending());
    clock.advance(499);
    assert_eq!(wakes.0.load(Relaxed), 0);
    clock.advance(1);
    assert_eq!(wakes.0.load(Relaxed), 1);
    assert!(run.as_mut().poll(&mut cx).is_pending());
    let before = wakes.0.load(Relaxed);
    stop.cancel();
    assert_eq!(wakes.0.load(Relaxed), before + 1);
    assert!(run.as_mut().poll(&mut cx).is_pending());
    let before = wakes.0.load(Relaxed);
    clock.advance(6);
    assert_eq!(wakes.0.load(Relaxed), before);
    clock.advance(1);
    assert_eq!(wakes.0.load(Relaxed), before + 1);
    assert_eq!(rt.block_on(run), (Err(Error::Cancel), 0));
}

#[test]
fn hundred_ready_replies() {
    cohort(0);
}

#[test]
fn short_batch_releases_only_covered_receipts() {
    for ends in [1, 9] {
        cohort(ends);
    }
}

fn cohort(ends: usize) {
    let rt = Runtime::new(1, 128).unwrap();
    let server = Arc::new(Server::default());
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    for id in (1..200).step_by(2) {
        io.frame(1, 5, id, GET);
    }
    let mut d = Driver::new(io, rt.spawner(), server.clone(), 1).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    let mut turns = 0;
    while d.tasks.len() < 100 {
        d.turn(&mut cx(), 0, &h).unwrap();
        turns += 1;
        assert!(turns <= 50);
    }
    for _ in 0..100 {
        join(&rt, &mut d);
    }
    d.wire.io.writes = 0;
    d.wire.io.out.clear();
    let driver = Arc::new(Wakes::default());
    let driver_waker = driver.clone().into();
    let mut ready = std::pin::pin!(d.budget.ready.notified());
    assert!(ready
        .as_mut()
        .poll(&mut std::task::Context::from_waker(&driver_waker))
        .is_pending());
    let head = block(Some((Status::OK, Some(64))), &Headers::new()).unwrap();
    let mut children = Vec::new();
    let mut polls = 0;
    for mut x in rx.try_iter() {
        let wake = Arc::new(Wakes::default());
        let waker = wake.clone().into();
        let head = &head;
        let mut reply = Box::pin(async move {
            assert_eq!(x.read(&mut [0]).await?, 0);
            x.started = true;
            x.send(true, false, head).await?;
            x.send(false, false, &[7; 64]).await?;
            x.send(false, true, &[]).await
        });
        assert!(reply
            .as_mut()
            .poll(&mut std::task::Context::from_waker(&waker))
            .is_pending());
        polls += 1;
        children.push((reply, wake));
    }
    assert_eq!(children.len(), 100);
    assert_eq!(driver.0.load(Relaxed), 1);
    assert!(ready.as_mut().poll(&mut cx()).is_ready());
    if ends != 0 {
        let notified = || {
            children
                .iter()
                .map(|(_, w)| w.0.load(Relaxed))
                .sum::<usize>()
        };
        d.wire.io.write = ends * (head.len() + 64 + 3 * 9) - 1;
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(notified(), ends - 1);
        d.wire.io.write = 1;
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.wire.io.frames().len(), ends * 3);
        assert_eq!(notified(), ends);
        d.wire.io.write = 0;
        let suffix = d.wire.codec.pending().to_vec();
        assert!(!suffix.is_empty());
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.wire.codec.pending(), suffix);
        assert_eq!(notified(), ends);
        d.wire.io.write = PAGE + 9;
        turns += 3;
    }
    let mut wakes = 0;
    while !children.is_empty() {
        d.turn(&mut cx(), 0, &h).unwrap();
        turns += 1;
        assert!(turns < 100);
        children.retain_mut(|(reply, wake)| {
            let count = wake.0.swap(0, Relaxed);
            if count == 0 {
                return true;
            }
            wakes += count;
            polls += 1;
            let waker = wake.clone().into();
            match reply
                .as_mut()
                .poll(&mut std::task::Context::from_waker(&waker))
            {
                Poll::Pending => true,
                Poll::Ready(result) => {
                    result.unwrap();
                    false
                }
            }
        });
    }
    d.turn(&mut cx(), 0, &h).unwrap();
    turns += 1;
    let frames = d.wire.io.frames();
    assert_eq!(frames.len(), 300);
    for id in (1..200).step_by(2) {
        let reply: Vec<_> = frames.iter().copied().filter(|f| f.2 == id).collect();
        assert_eq!(
            reply,
            [
                (1, 4, id, head.as_slice()),
                (0, 0, id, &[7; 64]),
                (0, 1, id, &[])
            ]
        );
    }
    assert_eq!((polls, wakes), (200, 100));
    if ends == 0 {
        let signals = d.budget.signals.load(Relaxed);
        let locks = d.budget.locks.load(Relaxed);
        eprintln!("100 replies: writes={} driver_turns={turns} child_polls={polls} child_wakes={wakes} driver_wakes={} driver_signals={signals} mailbox_locks={locks} payload_boxes=200", d.wire.io.writes, driver.0.load(Relaxed));
        assert_eq!((d.wire.io.writes, turns), (10, 61));
        assert!(signals <= 11 && locks <= 1300);
    }
    assert_eq!(d.budget.output.load(Relaxed), 0);
    assert_eq!(d.budget.used.load(Relaxed), BASE);
    drop(d);
    assert_eq!(server.0.load(Relaxed), 0);
}

// One invocation owns the process-wide timer used by the join deadlines.
#[cfg(miri)]
#[test]
fn miri_driver() {
    reset_middle_or_fail_flush_preserves_first_receipt();
    cancelled_read_preserves_bytes_and_cancelled_write_resets_only_its_stream();
    shutdown_stops_admission_and_joins();
    ritsu::internal::shutdown_idle_timer().unwrap();
}

#[test]
fn reset_middle_or_fail_flush_preserves_first_receipt() {
    for fail in [false, true] {
        let (rt, mut d, first, server) = replay(5);
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        let mut owners = vec![first];
        for id in [3, 5] {
            d.wire.io.frame(1, 5, id, GET);
            d.turn(&mut cx(), 0, &h).unwrap();
            join(&rt, &mut d);
            owners.push(rx.try_recv().unwrap());
        }
        owners.iter_mut().for_each(accept);
        let mut receipts: Vec<_> = owners
            .iter()
            .map(|x| Box::pin(x.send(false, true, &[])))
            .collect();
        for r in &mut receipts {
            assert!(r.as_mut().poll(&mut cx()).is_pending());
        }
        d.wire.io.write = 3 * 9 + 1 + 5;
        d.turn(&mut cx(), 0, &h).unwrap();
        let first = d.wire.io.frames()[0].2;
        let suffix = d.wire.codec.pending().to_vec();
        assert_eq!(suffix.len(), 2 * d.wire.io.write);
        let middle = u32::from_be_bytes(suffix[5..9].try_into().unwrap());
        assert_ne!(first, middle);
        for (id, r) in [1, 3, 5].into_iter().zip(&mut receipts) {
            assert_eq!(
                r.as_mut().poll(&mut cx()),
                if id == first {
                    Poll::Ready(Ok(()))
                } else {
                    Poll::Pending
                }
            );
        }
        d.wire.io.write = 0;
        if !fail {
            d.wire.io.frame(3, 0, middle, &8u32.to_be_bytes());
        }
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.wire.codec.pending(), suffix);
        d.wire.io.write = PAGE;
        d.wire.io.fail_flush = fail;
        let result = d.turn(&mut cx(), 0, &h);
        assert_eq!(&d.wire.io.out[33..], suffix);
        let budget = d.budget.clone();
        let driver = if fail {
            assert_eq!(result, Err(Error::Cancel));
            assert!(d.wire.flushed < d.wire.selected);
            drop(d);
            None
        } else {
            result.unwrap();
            Some(d)
        };
        for (id, mut r) in [1, 3, 5].into_iter().zip(receipts) {
            if id != first {
                assert_eq!(
                    r.as_mut().poll(&mut cx()),
                    Poll::Ready(if fail || id == middle {
                        Err(())
                    } else {
                        Ok(())
                    })
                );
            }
        }
        drop(owners);
        assert_eq!(budget.output.load(Relaxed), 0);
        drop((driver, budget));
        assert_eq!(server.0.load(Relaxed), 0);
    }
}

#[test]
fn active_and_terminal_pieces_share_the_same_32k_limit() {
    let (_rt, mut d, mut x, _) = replay(0);
    x.started = true;
    let data = [1; PAGE];
    let h = Arc::new(hang);
    for _ in 0..2 {
        assert_eq!(
            std::pin::pin!(x.send(false, false, &data)).poll(&mut cx()),
            Poll::Ready(Ok(()))
        );
    }
    d.turn(&mut cx(), 0, &h).unwrap();
    let mut last = Box::pin(x.send(false, true, &data));
    assert!(last.as_mut().poll(&mut cx()).is_pending());
    assert_eq!(d.budget.output.load(Relaxed), 32768);
    d.wire.io.frame(8, 0, 1, &(PAGE as u32).to_be_bytes());
    d.turn(&mut cx(), 0, &h).unwrap();
    assert!(last.as_mut().poll(&mut cx()).is_pending());
    assert_eq!(d.budget.output.load(Relaxed), 32768);
    drop(last);
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(d.budget.output.load(Relaxed), 0);
}

#[test]
fn owned_data_keeps_the_exact_suffix_through_short_writes_and_reset() {
    for reset in [false, true] {
        let (_rt, mut d, mut x, _) = replay(PAGE as u32);
        x.started = true;
        let bytes: Vec<_> = (0..PAGE).map(|n| n as u8).collect();
        let ptr = bytes.as_ptr();
        let mut end = std::pin::pin!(x.body(Piece::Keep(bytes.into()), true));
        assert!(end.as_mut().poll(&mut cx()).is_pending());
        let h = Arc::new(hang);
        let mut sent = 0;
        for n in [0, 4, 0, 137, 0, 8192] {
            d.wire.io.write = n;
            d.turn(&mut cx(), 0, &h).unwrap();
            sent += n;
            let part = d.wire.payload.first.as_ref().unwrap();
            assert_eq!(part.cmd.bytes.as_ptr(), ptr);
            assert_eq!(part.pos, sent.saturating_sub(9));
            assert_eq!(d.wire.pending(), PAGE + 9 - sent);
            assert_eq!(d.budget.output.load(Relaxed), PAGE);
            assert!(end.as_mut().poll(&mut cx()).is_pending());
        }
        if reset {
            d.wire.io.frame(3, 0, 1, &8u32.to_be_bytes());
        }
        d.wire.io.write = PAGE;
        d.wire.io.flush = false;
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.budget.output.load(Relaxed), 0);
        let expected: Vec<_> = (0..PAGE).map(|n| n as u8).collect();
        assert_eq!(d.wire.io.frames(), [(0, 1, 1, &expected[..])]);
        if !reset {
            assert!(end.as_mut().poll(&mut cx()).is_pending());
            d.wire.io.flush = true;
            d.turn(&mut cx(), 0, &h).unwrap();
        }
        assert_eq!(
            end.as_mut().poll(&mut cx()),
            Poll::Ready(if reset { Err(()) } else { Ok(()) })
        );
    }
}

#[test]
fn pair_releases_each_owner_and_receipt_at_its_own_cut() {
    let (rt, mut d, mut first, _) = replay(MIB as u32);
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.wire.io.frame(1, 5, 3, GET);
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    let mut second = rx.try_recv().unwrap();
    first.started = true;
    second.started = true;
    let mut a = std::pin::pin!(first.send(false, true, &[1; 256]));
    let mut b = std::pin::pin!(second.send(false, true, &[3; 256]));
    assert!(a.as_mut().poll(&mut cx()).is_pending());
    assert!(b.as_mut().poll(&mut cx()).is_pending());
    d.wire.io.write = 0;
    d.turn(&mut cx(), 0, &h).unwrap();
    let id = d.wire.payload.first.as_ref().unwrap().id;
    assert_eq!(d.wire.payload.second.as_ref().unwrap().id, 4 - id);
    for (n, held) in [(264, 512), (1, 256), (4, 256), (5, 256), (255, 256), (1, 0)] {
        d.wire.io.write = n;
        d.turn(&mut cx(), 0, &h).unwrap();
        assert_eq!(d.budget.output.load(Relaxed), held);
        assert_eq!(
            first.mail.lock().slot.receipt(),
            Ok(held == 0 || (held == 256 && id == 1))
        );
        assert_eq!(
            second.mail.lock().slot.receipt(),
            Ok(held == 0 || (held == 256 && id == 3))
        );
    }
    assert_eq!(
        d.wire.io.frames(),
        [
            (0, 1, id, &[id as u8; 256][..]),
            (0, 1, 4 - id, &[(4 - id) as u8; 256][..])
        ]
    );
    assert_eq!(a.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
    assert_eq!(b.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
}

#[test]
fn active_pair_blocks_refill_and_split_grant_keeps_the_allocation() {
    let (rt, mut d, mut x, _) = replay((PAGE + 300) as u32);
    x.started = true;
    let bytes = vec![2; PAGE];
    let ptr = bytes.as_ptr();
    rt.block_on(x.send(false, false, &[1; PAGE])).unwrap();
    rt.block_on(x.body(Piece::Keep(bytes.into()), false))
        .unwrap();
    let h = Arc::new(hang);
    d.wire.io.write = 0;
    d.turn(&mut cx(), 0, &h).unwrap();
    let part = d.wire.payload.second.as_ref().unwrap();
    assert_eq!((part.cmd.bytes.as_ptr(), part.end), (ptr, 300));
    let mut tail = std::pin::pin!(x.send(false, true, &[3; PAGE]));
    assert!(tail.as_mut().poll(&mut cx()).is_pending());
    assert_eq!(d.budget.output.load(Relaxed), 2 * PAGE);
    d.wire.io.write = PAGE + 9;
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(d.budget.output.load(Relaxed), PAGE);
    assert!(tail.as_mut().poll(&mut cx()).is_pending());
    assert_eq!(d.budget.output.load(Relaxed), 2 * PAGE);
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.write = 0;
    d.wire.io.frame(8, 0, 1, &(2 * PAGE as u32).to_be_bytes());
    d.turn(&mut cx(), 0, &h).unwrap();
    let part = d.wire.payload.first.as_ref().unwrap();
    assert_eq!((part.cmd.bytes.as_ptr(), part.pos), (ptr, 300));
    d.wire.io.write = 64 * 1024;
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(tail.as_mut().poll(&mut cx()), Poll::Ready(Ok(())));
    assert_eq!(d.budget.output.load(Relaxed), 0);
    assert_eq!(
        d.wire.io.frames(),
        [
            (0, 0, 1, &[1; PAGE][..]),
            (0, 0, 1, &[2; 300][..]),
            (0, 0, 1, &[2; PAGE - 300][..]),
            (0, 1, 1, &[3; PAGE][..])
        ]
    );
}

#[test]
fn body_notice_survives_cancellation_after_selection() {
    for (ty, flags, payload, expected) in [
        (0, 0, &b"next"[..], Ok(&b"next"[..])),
        (0, 1, &b""[..], Ok(&b""[..])),
        (1, 5, &b""[..], Ok(&b""[..])),
        (3, 0, &[0; 4][..], Err(())),
    ] {
        let (rt, mut d) = setup();
        let (tx, rx) = std::sync::mpsc::channel();
        let h = Arc::new(move |x: Endpoint| {
            tx.send(x).unwrap();
            async { Ok(()) }
        });
        d.wire.io.frame(1, 4, 1, GET);
        d.wire.io.frame(0, 0, 1, b"first");
        d.turn(&mut cx(), 0, &h).unwrap();
        join(&rt, &mut d);
        let mut x = rx.try_recv().unwrap();
        assert_eq!(rt.block_on(x.read_chunk()).unwrap(), b"first");
        let wakes = Arc::new(Wakes::default());
        let waker = std::task::Waker::from(wakes.clone());
        {
            let read = std::pin::pin!(x.read_chunk());
            assert!(read
                .poll(&mut std::task::Context::from_waker(&waker))
                .is_pending());
            d.wire.io.frame(ty, flags, 1, payload);
            d.turn(&mut cx(), 1, &h).unwrap();
            assert_eq!(wakes.0.load(Relaxed), 1);
        }
        // The selected wait was dropped without a repoll. No second frame or timer.
        assert_eq!(
            std::pin::pin!(x.read_chunk()).poll(&mut cx()),
            Poll::Ready(expected.map(<[u8]>::to_vec))
        );
    }
}

#[test]
fn chunk_wait_rechecks_after_cancellation_and_mixed_reads() {
    let (_rt, _d, mut x, _server) = replay(0);
    let mail = x.mail.clone();
    let deliver = |bytes: &[u8], end| {
        mail.lock().push(&mail.budget, bytes, end).unwrap();
        mail.changed.notify_one();
    };
    deliver(b"a", false);
    assert_eq!(
        std::pin::pin!(x.read_chunk()).poll(&mut cx()),
        Poll::Ready(Ok(vec![b'a']))
    );
    // Consume the stale notification, register, then cancel before delivery.
    assert!(std::pin::pin!(x.read_chunk()).poll(&mut cx()).is_pending());
    deliver(b"b", false);
    assert_eq!(
        std::pin::pin!(x.read_chunk()).poll(&mut cx()),
        Poll::Ready(Ok(vec![b'b']))
    );
    {
        // A byte read can consume the signal while leaving a queued suffix.
        let mut buf = [0];
        let mut read = std::pin::pin!(x.read(&mut buf));
        assert!(read.as_mut().poll(&mut cx()).is_pending());
        deliver(b"cd", true);
        assert_eq!(read.poll(&mut cx()), Poll::Ready(Ok(1)));
    }
    assert_eq!(
        std::pin::pin!(x.read_chunk()).poll(&mut cx()),
        Poll::Ready(Ok(vec![b'd']))
    );
    assert_eq!(
        std::pin::pin!(x.read_chunk()).poll(&mut cx()),
        Poll::Ready(Ok(vec![]))
    );
}

#[test]
fn warm_upload_counts() {
    use scopebudget::{assert_wakes, Level::Deny, Scope};
    type Previous = (ritsu_http_proto::h2::streams::Request, Arc<Mail>, bool);
    assert_eq!(size_of::<Endpoint>(), size_of::<Previous>());
    let (rt, mut d) = setup();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.out.clear();
    d.wire.io.reads = 0;
    d.wire.io.writes = 0;
    d.wire.io.frame(4, 1, 0, &[]);
    d.wire.io.frame(1, 4, 1, b"\x83\x86\x84\x01\x01x");
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    let mut x = rx.try_recv().unwrap();
    let wakes = Arc::new(Wakes::default());
    let waker = std::task::Waker::from(wakes.clone());
    let mut context = std::task::Context::from_waker(&waker);
    let mut handler = std::pin::pin!(async move {
        for _ in 0..MIB / PAGE {
            assert_eq!(x.read_chunk().await.unwrap(), [42; PAGE]);
        }
        assert!(x.read_chunk().await.unwrap().is_empty());
        x.started = true;
        let head = block(Some((Status::OK, Some(64))), &Headers::new()).unwrap();
        x.send(true, false, &head).await.unwrap();
        x.body(Piece::Keep(std::borrow::Cow::Borrowed(&[1; 64])), false)
            .await
            .unwrap();
        x.send(false, true, &[]).await.unwrap();
    });
    assert!(handler.as_mut().poll(&mut context).is_pending());
    // One page per delivery; the header turn collects the previous consumption.
    for i in 1..=MIB / PAGE {
        d.wire
            .io
            .frame(0, u8::from(i == MIB / PAGE), 1, &[42; PAGE]);
        assert_wakes!(
            Scope::new("ritsu-http::h2::Driver::turn::body_delivery", Deny),
            &wakes.0,
            1,
            {
                for _ in 0..2 {
                    d.turn(&mut cx(), 0, &h).unwrap();
                }
            }
        );
        assert_eq!(wakes.0.load(Relaxed), i);
        assert!(handler.as_mut().poll(&mut context).is_pending());
    }
    d.turn(&mut cx(), 0, &h).unwrap();
    assert_eq!(wakes.0.load(Relaxed), 65);
    assert!(handler.as_mut().poll(&mut context).is_ready());
    d.turn(&mut cx(), 0, &h).unwrap();
    let io = &d.wire.io;
    let locks = d.budget.locks.load(Relaxed);
    let signals = d.budget.signals.load(Relaxed);
    let updates = io.frames().iter().filter(|f| f.0 == 8).count();
    eprintln!(
        "upload MiB: reads={} writes={} handler=66 wakes=65 signals={signals} locks={locks} updates={updates}",
        io.reads, io.writes
    );
    assert!(locks <= 205);
    assert_eq!((io.reads, io.writes, signals, updates), (131, 32, 65, 33));
    assert_eq!(io.frames().last().unwrap(), &(0, 1, 1, &[][..]));
    assert_eq!(d.budget.used.load(Relaxed), BASE);
}

#[test]
fn ready_batch_delivers_to_each_reader_before_peer_progress() {
    let (rt, mut d) = setup();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    for id in [1, 3] {
        d.wire.io.frame(1, 4, id, GET);
    }
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    let mut readers = [rx.try_recv().unwrap(), rx.try_recv().unwrap()];
    readers.sort_by_key(|x| x.stream_id);
    let wakes = [Arc::new(Wakes::default()), Arc::new(Wakes::default())];
    let wakers = wakes.each_ref().map(|w| std::task::Waker::from(w.clone()));
    let [a, b] = &mut readers;
    let mut a = std::pin::pin!(a.read_chunk());
    let mut b = std::pin::pin!(b.read_chunk());
    assert!(a
        .as_mut()
        .poll(&mut std::task::Context::from_waker(&wakers[0]))
        .is_pending());
    assert!(b
        .as_mut()
        .poll(&mut std::task::Context::from_waker(&wakers[1]))
        .is_pending());
    for id in [1, 3] {
        d.wire.io.frame(0, 0, id, &[id as u8; PAGE]);
    }
    d.step(&mut cx(), 1, &h, true).unwrap();
    assert!(wakes.iter().all(|w| w.0.load(Relaxed) == 1));
    assert_eq!(a.poll(&mut cx()), Poll::Ready(Ok(vec![1; PAGE])));
    assert_eq!(b.poll(&mut cx()), Poll::Ready(Ok(vec![3; PAGE])));
}

#[test]
fn ready_upload_counts() {
    let (rt, mut d) = setup();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = Arc::new(move |x: Endpoint| {
        tx.send(x).unwrap();
        async { Ok(()) }
    });
    d.turn(&mut cx(), 0, &h).unwrap();
    d.wire.io.frame(4, 1, 0, &[]);
    d.wire.io.frame(1, 4, 1, b"\x83\x86\x84\x01\x01x");
    d.turn(&mut cx(), 0, &h).unwrap();
    join(&rt, &mut d);
    d.wire.io.out.clear();
    d.wire.io.positive_reads = 0;
    d.wire.io.writes = 0;
    let mut x = rx.try_recv().unwrap();
    let wakes = Arc::new(Wakes::default());
    let waker = std::task::Waker::from(wakes.clone());
    let mut context = std::task::Context::from_waker(&waker);
    let mut handler = std::pin::pin!(async {
        let mut received = 0;
        loop {
            let page = x.read_chunk().await.unwrap();
            if page.is_empty() {
                break;
            }
            for &b in &page {
                assert_eq!(b, (received % 251) as u8);
                received += 1;
            }
        }
        assert_eq!(received, MIB);
    });
    assert!(handler.as_mut().poll(&mut context).is_pending());
    let mut sent = 0;
    let mut stream_room = 65535;
    let mut conn_room = MIB;
    let mut turns = 0;
    let mut updates = 0;
    while sent < MIB {
        assert!(stream_room > 0 && conn_room > 0);
        while sent < MIB && stream_room != 0 && conn_room != 0 {
            // Preserve the application's page boundaries across the stream window.
            let n = (PAGE - sent % PAGE).min(stream_room).min(conn_room);
            let end = sent + n;
            let payload: Vec<_> = (sent..end).map(|i| (i % 251) as u8).collect();
            d.wire.io.frame(0, u8::from(end == MIB), 1, &payload);
            sent = end;
            stream_room -= n;
            conn_room -= n;
        }
        while !d.wire.io.input.is_empty() || d.wire.pos != d.wire.end {
            turns += 1;
            assert!(turns <= 20);
            d.step(&mut cx(), 0, &h, true).unwrap();
            assert_eq!(wakes.0.load(Relaxed), turns);
            assert_eq!(handler.as_mut().poll(&mut context).is_ready(), sent == MIB);
        }
        d.step(&mut cx(), 0, &h, true).unwrap();
        for (ty, _, id, body) in d.wire.io.frames() {
            assert_eq!(ty, 8);
            let n = u32::from_be_bytes(body.try_into().unwrap()) as usize;
            if id == 0 {
                conn_room += n;
            } else {
                assert_eq!(id, 1);
                stream_room += n;
            }
            updates += 1;
        }
        d.wire.io.out.clear();
    }
    let reads = d.wire.io.positive_reads;
    let signals = d.budget.signals.load(Relaxed);
    let writes = d.wire.io.writes;
    eprintln!("ready MiB: receives={reads} delivery_wakes={turns} signals={signals} writes={writes} updates={updates}");
    assert!(signals <= 20 && writes <= 20);
    assert!(reads <= 136);
}

#[test]
fn serial_response_counts() {
    for size in [64, MIB] {
        let (_rt, mut d, mut x, server) = replay(MIB as u32);
        let data: Vec<_> = (0..size).map(|i| (i % 251) as u8).collect();
        let head = block(Some((Status::OK, Some(size as u64))), &Headers::new()).unwrap();
        // Accept a complete offer; short writes are exercised separately.
        d.wire.io.write = 64 * 1024;
        // Count only response publication through receipt, not setup or retirement.
        let before = d.budget.locks.load(Relaxed);
        let signals = d.budget.signals.load(Relaxed);
        x.started = true;
        let mut response = Box::pin(async {
            x.send(true, false, &head).await?;
            for piece in data.chunks(PAGE) {
                x.send(false, false, piece).await?;
            }
            x.send(false, true, &[]).await
        });
        let mut waits = 0;
        loop {
            if let Poll::Ready(result) = response.as_mut().poll(&mut cx()) {
                result.unwrap();
                break;
            }
            waits += 1;
            assert!(waits <= 130);
            d.turn(&mut cx(), 0, &Arc::new(hang)).unwrap();
        }
        drop(response);
        let frames = d.wire.io.frames();
        assert_eq!(
            (d.wire.io.writes, waits),
            if size == 64 { (1, 1) } else { (34, 33) }
        );
        assert_eq!(frames[0], (1, 4, 1, head.as_slice()));
        assert_eq!(frames.len(), size.div_ceil(PAGE) + 2);
        for (frame, bytes) in frames[1..].iter().zip(data.chunks(PAGE)) {
            assert_eq!(*frame, (0, 0, 1, bytes));
        }
        assert_eq!(*frames.last().unwrap(), (0, 1, 1, &[][..]));
        let vectors = d.wire.io.vectors;
        assert_eq!(vectors, if size == 64 { 0 } else { 33 });
        let locks = d.budget.locks.load(Relaxed) - before;
        let signals = d.budget.signals.load(Relaxed) - signals;
        eprintln!(
            "size={size} writes={} waits={waits} vectors={vectors} mailbox_locks={locks} driver_signals={signals}",
            d.wire.io.writes
        );
        assert_eq!(d.budget.output.load(Relaxed), 0);
        drop((x, d));
        assert_eq!(server.0.load(Relaxed), 0);
    }
}
