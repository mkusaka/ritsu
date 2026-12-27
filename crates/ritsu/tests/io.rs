use ritsu::{
    blocking::Pool,
    internal::Driver,
    io::{TcpListener, TcpStream},
    sim::Clock,
    time, LocalExecutor,
};
use std::{
    sync::{mpsc, Arc},
    time::Duration,
};

#[test]
fn virtual_deadlines_and_cancellation() {
    let clock = Clock::default();
    let ex = LocalExecutor::new();
    let a = ex.spawn_local(clock.sleep(5));
    let b = ex.spawn_local(clock.sleep(5));
    assert!(ex.tick() && ex.tick());
    drop(a);
    assert!(ex.tick());
    clock.advance(4);
    assert!(!ex.tick());
    clock.advance(1);
    assert_eq!(clock.now(), 5);
    assert!(ex.tick());
    ex.run_until(b).unwrap();
    ex.run_until(clock.sleep(0));
}

#[test]
fn cancellation_retains_buffer_until_driver_ack() {
    let mut d = Driver::default();
    let buffer = Arc::new([0; 16]);
    let (id, rx) = d.prepare(buffer.clone());
    assert!(!d.complete(id));
    assert!(d.submit(id));
    assert!(!d.submit(id));
    assert!(d.cancel(id));
    drop(rx);
    assert_eq!(Arc::strong_count(&buffer), 2);
    assert!(d.complete(id));
    assert_eq!(Arc::strong_count(&buffer), 1);
    let (new_id, rx) = d.prepare(buffer.clone());
    assert!(!d.complete(id));
    assert!(d.cancel(new_id));
    assert!(!d.submit(new_id));
    assert!(LocalExecutor::new().run_until(rx).unwrap().cancelled);
}

#[test]
fn completion_wins_before_cancel() {
    let mut d = Driver::default();
    let (id, rx) = d.prepare(42);
    assert!(d.submit(id));
    assert!(d.complete(id));
    assert!(!d.cancel(id));
    let done = LocalExecutor::new().run_until(rx).unwrap();
    assert_eq!(done.buffer, 42);
    assert!(!done.cancelled);
}

#[test]
fn loopback_and_deadlines() {
    let ex = LocalExecutor::new();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let addr = listener.local_addr().unwrap();
    let server = ex.spawn_local(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        s.write_all(b"R").await.unwrap();
    });
    ex.run_until(time::timeout(Duration::from_secs(5), async {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let mut b = [0];
        assert_eq!(s.read(&mut b).await.unwrap(), 1);
        assert_eq!(b, *b"R");
        server.await.unwrap();
    }))
    .unwrap();
    assert_eq!(
        ex.run_until(time::timeout(
            Duration::from_millis(1),
            std::future::pending::<()>()
        )),
        Err(time::Elapsed)
    );
    assert_eq!(
        ex.run_until(time::timeout(Duration::ZERO, async { 42 })),
        Ok(42)
    );
}

#[test]
fn blocking_admission_and_shutdown() {
    let pool = Pool::new(1, 1).unwrap();
    let (start, started) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    let first = pool
        .submit(move || {
            start.send(()).unwrap();
            wait.recv().unwrap()
        })
        .unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = pool.read("Cargo.toml".into()).unwrap();
    assert!(pool.submit(|| 1).unwrap_err().is_full());
    go.send(42).unwrap();
    pool.shutdown();
    let ex = LocalExecutor::new();
    assert_eq!(ex.run_until(first), Ok(42));
    assert!(!ex.run_until(second).unwrap().unwrap().is_empty());
}

#[test]
fn datagrams_preserve_packet_boundaries_and_peer() {
    use ritsu::io::UdpSocket;
    let a = UdpSocket::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let b = UdpSocket::bind(([127, 0, 0, 1], 0).into()).unwrap();
    LocalExecutor::new()
        .run_until(time::timeout(Duration::from_secs(3), async {
            let mut buffer = [0; 8];
            for data in [b"".as_slice(), b"Ritsu"] {
                assert_eq!(
                    a.send_to(data, b.local_addr().unwrap()).await.unwrap(),
                    data.len()
                );
                let (n, addr) = b.recv_from(&mut buffer).await.unwrap();
                assert_eq!(&buffer[..n], data);
                assert_eq!(addr, a.local_addr().unwrap());
            }
        }))
        .unwrap();
}

#[cfg(unix)]
#[test]
fn unix_stream_delivers_data_then_eof() {
    let (mut a, mut b) = ritsu::io::UnixStream::pair().unwrap();
    LocalExecutor::new()
        .run_until(time::timeout(Duration::from_secs(3), async {
            assert_eq!(a.write(b"x").await.unwrap(), 1);
            drop(a);
            let mut buf = [0];
            assert_eq!(b.read(&mut buf).await.unwrap(), 1);
            assert_eq!(&buf, b"x");
            assert_eq!(b.read(&mut buf).await.unwrap(), 0);
        }))
        .unwrap();
}

#[test]
fn blocking_workers_receive_independently_and_drain_after_panic() {
    let pool = Pool::new(4, 8).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut releases = Vec::new();
    let mut jobs = Vec::new();
    for id in 0..4 {
        let started = tx.clone();
        let (release, wait) = std::sync::mpsc::channel();
        releases.push(release);
        jobs.push(
            pool.submit(move || {
                started.send(std::thread::current().id()).unwrap();
                wait.recv().unwrap();
                id
            })
            .unwrap(),
        );
    }
    let mut ids = std::collections::HashSet::new();
    for _ in 0..4 {
        ids.insert(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap());
    }
    assert_eq!(ids.len(), 4);
    let failed = pool.submit(|| -> usize { panic!("worker panic") }).unwrap();
    let last = pool.submit(|| 42).unwrap();
    for release in releases {
        release.send(()).unwrap();
    }
    pool.shutdown();
    let owner = ritsu::LocalExecutor::new();
    for (id, job) in jobs.into_iter().enumerate() {
        assert_eq!(owner.run_until(job).unwrap(), id);
    }
    assert!(owner.run_until(failed).is_err());
    assert_eq!(owner.run_until(last).unwrap(), 42);
}

#[test]
fn ready_socket_yields_within_the_poll_budget() {
    use ritsu::io::AsyncRead;
    const BYTES: usize = 4 * ritsu::coop::DEFAULT_BUDGET as usize;
    let ex = LocalExecutor::new();
    let (mut client, mut server) = ex
        .run_until(time::timeout(Duration::from_secs(20), async {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
            let addr = listener.local_addr().unwrap();
            let mut client = TcpStream::connect(addr).await.unwrap();
            let (server, _) = listener.accept().await.unwrap();
            client.write_all(&[1; BYTES]).await.unwrap();
            // Wait until every byte is ready.
            while server.peek(&mut [0; BYTES]).await.unwrap() < BYTES {
                ritsu::coop::yield_now().await;
            }
            (client, server)
        }))
        .unwrap();
    // Every read and write could finish without waiting. One executor turn
    // must still stop early and leave the rest for later turns.
    let progress = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = progress.clone();
    let read = ex.spawn_local(async move {
        for n in 1..=BYTES {
            AsyncRead::read(&mut server, &mut [0]).await.unwrap();
            seen.set(n);
        }
        server
    });
    assert!(ex.tick());
    assert!(progress.get() > 0 && progress.get() < BYTES);
    let _server = ex
        .run_until(time::timeout(Duration::from_secs(20), read))
        .unwrap()
        .unwrap();
    progress.set(0);
    let seen = progress.clone();
    let write = ex.spawn_local(async move {
        for n in 1..=BYTES {
            client.write(&[2]).await.unwrap();
            seen.set(n);
        }
    });
    assert!(ex.tick());
    assert!(progress.get() > 0 && progress.get() < BYTES);
    ex.run_until(time::timeout(Duration::from_secs(20), write))
        .unwrap()
        .unwrap();
}
