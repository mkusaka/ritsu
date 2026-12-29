use super::*;
use std::task::Poll;

// Hand the exchange back to the test so every poll and driver turn is explicit.
fn replay(window: u32) -> (Runtime, Driver<Socket>, Endpoint, Arc<Server>) {
    let rt = Runtime::new(1, 16).unwrap();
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
    assert!(blocked.as_mut().poll(&mut cx()).is_pending());
    d.turn(&mut cx(), 30000, &h).unwrap();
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

#[test]
fn serial_response_counts() {
    for size in [64, MIB] {
        let (_rt, mut d, mut x, server) = replay(MIB as u32);
        let data: Vec<_> = (0..size).map(|i| (i % 251) as u8).collect();
        let head = block(Some((Status::OK, Some(size as u64))), &Headers::new()).unwrap();
        // The same commands as start, 64 KiB writes split by the facade, then finish.
        x.started = true;
        let mut response = Box::pin(async {
            x.send(true, false, &head).await?;
            for piece in data.chunks(CHUNK) {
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
            if size == 64 { (1, 1) } else { (128, 65) }
        );
        assert_eq!(frames[0], (1, 4, 1, head.as_slice()));
        assert_eq!(frames.len(), size.div_ceil(CHUNK) + 2);
        for (frame, bytes) in frames[1..].iter().zip(data.chunks(CHUNK)) {
            assert_eq!(*frame, (0, 0, 1, bytes));
        }
        assert_eq!(*frames.last().unwrap(), (0, 1, 1, &[][..]));
        eprintln!(
            "size={size} writes={} waits={waits} payload_boxes={} body_copy_bytes={}",
            d.wire.io.writes,
            frames.len() - 1,
            2 * size
        );
        assert_eq!(d.budget.output.load(Relaxed), 0);
        drop((x, d));
        assert_eq!(server.0.load(Relaxed), 0);
    }
}
