use ritsu::{
    blocking::{Pool, Rejected},
    io::{self, Listener, Stream},
    sim::{Clock, Driver},
    LocalExecutor,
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
    let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let addr = listener.local_addr().unwrap();
    let server = ex.spawn_local(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        s.write_all(b"R").await.unwrap();
    });
    ex.run_until(io::timeout(Duration::from_secs(5), async {
        let mut s = Stream::connect(addr).await.unwrap();
        let mut b = [0];
        assert_eq!(s.read(&mut b).await.unwrap(), 1);
        assert_eq!(b, *b"R");
        server.await.unwrap();
    }))
    .unwrap();
    assert_eq!(
        ex.run_until(io::timeout(
            Duration::from_millis(1),
            std::future::pending::<()>()
        )),
        Err(io::Elapsed)
    );
    assert_eq!(
        ex.run_until(io::timeout(Duration::ZERO, async { 42 })),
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
    assert!(matches!(pool.submit(|| 1), Err(Rejected::Full)));
    go.send(42).unwrap();
    pool.shutdown();
    let ex = LocalExecutor::new();
    assert_eq!(ex.run_until(first), Ok(42));
    assert!(!ex.run_until(second).unwrap().unwrap().is_empty());
}
