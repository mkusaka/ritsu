use ritsu::{
    io::{self, BufferPool},
    time,
    time::Timer,
    LocalExecutor,
};
use std::{
    future::{pending, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
    time::{Duration, Instant},
};
const LIMIT: Duration = Duration::from_secs(3);

#[test]
fn timer_reset_listener_replacement_and_elapsed_deadline() {
    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let ex = LocalExecutor::new();
    let counter = Arc::new(Count::default());
    let first = Waker::from(counter.clone());
    let mut timer = Timer::after(LIMIT);
    assert!(Pin::new(&mut timer)
        .poll(&mut Context::from_waker(&first))
        .is_pending());
    assert_eq!(Arc::strong_count(&counter), 3);
    assert!(Pin::new(&mut timer)
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert_eq!(Arc::strong_count(&counter), 2);
    timer.set_after(Duration::from_millis(1));
    let fired = ex.run_until(time::timeout(LIMIT, timer)).unwrap();
    assert!(fired <= Instant::now());
    assert_eq!(counter.0.load(Ordering::Relaxed), 0);
    assert_eq!(
        ex.run_until(time::timeout_at(Instant::now(), pending::<()>())),
        Err(time::Elapsed)
    );
    assert_eq!(
        ex.run_until(time::timeout_at(Instant::now(), async { 7 })),
        Ok(7)
    );
}

#[cfg(unix)]
#[test]
fn cancelled_read_recycles_cleared_allocation_and_preserves_data() {
    use io::{AsyncRead, AsyncWrite};
    let ex = LocalExecutor::new();
    let pool = BufferPool::new(1, 32).unwrap();
    let (mut tx, mut rx) = io::UnixStream::pair().unwrap();
    ex.run_until(time::timeout(LIMIT, async {
        let mut b = pool.acquire().await;
        b.fill(5);
        let address = b.as_ptr();
        assert!(pool.try_acquire().is_none());
        assert!(time::timeout(Duration::from_millis(1), rx.read_owned(b))
            .await
            .is_err());
        assert_eq!(pool.available(), 1);
        let mut b = pool.acquire().await;
        assert_eq!(b.as_ptr(), address);
        assert_eq!(&*b, &[0; 32]);
        b[..3].copy_from_slice(b"msg");
        let (result, b) = tx.write_owned(b, 33).await;
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        let (result, mut b) = tx.write_owned(b, 3).await;
        assert_eq!(result.unwrap(), 3);
        b.fill(0);
        let (result, b) = rx.read_owned(b).await;
        assert_eq!(result.unwrap(), 3);
        assert_eq!(&b[..3], b"msg");
        assert_eq!(address, b.as_ptr());
    }))
    .unwrap();
    assert_eq!(pool.available(), 1);
}

#[test]
fn pool_cancel_after_selection_restores_capacity() {
    let pool = BufferPool::new(1, 8).unwrap();
    let held = pool.try_acquire().unwrap();
    let mut pending = Box::pin(pool.acquire());
    assert!(pending
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    drop(held);
    assert_eq!(pool.available(), 0);
    drop(pending);
    assert_eq!(pool.available(), 1);
    assert!(BufferPool::new(0, 2).is_err());
    assert!(BufferPool::new(2, 0).is_err_and(|e| e.kind() == std::io::ErrorKind::InvalidInput));
    assert!(BufferPool::new(2, usize::MAX).is_err());
}

#[test]
fn connected_udp_and_partial_stream_shutdown() {
    use std::net::Shutdown;
    let ex = LocalExecutor::new();
    ex.run_until(time::timeout(LIMIT, async {
        let a = io::UdpSocket::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let b = io::UdpSocket::bind(([127, 0, 0, 1], 0).into()).unwrap();
        a.connect(b.local_addr().unwrap()).unwrap();
        b.connect(a.local_addr().unwrap()).unwrap();
        let mut bytes = [0; 4];
        a.send(b"one").await.unwrap();
        assert_eq!(b.recv(&mut bytes).await.unwrap(), 3);
        let server = io::TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = server.local_addr().unwrap();
        let mut client = io::TcpStream::connect(addr).await.unwrap();
        client.set_nodelay(true).unwrap();
        let (mut peer, source) = server.accept().await.unwrap();
        assert_eq!(client.peer_addr().unwrap(), addr);
        assert_eq!(client.local_addr().unwrap(), source);
        let slices = [std::io::IoSlice::new(b"te"), std::io::IoSlice::new(b"st")];
        let n = client.write_vectored(&slices).await.unwrap();
        client.write_all(&b"test"[n..]).await.unwrap();
        assert_eq!(
            client
                .write_vectored(&[std::io::IoSlice::new(b"!")])
                .await
                .unwrap(),
            1
        );
        client.shutdown(Shutdown::Write).unwrap();
        let mut total = 0;
        while total < bytes.len() {
            let count = peer.read(&mut bytes[total..]).await.unwrap();
            assert!(count > 0);
            total += count;
        }
        assert_eq!(&bytes, b"test");
        assert_eq!(peer.read(&mut bytes).await.unwrap(), 1);
        assert_eq!(bytes[0], b'!');
        assert_eq!(peer.read(&mut bytes).await.unwrap(), 0);
    }))
    .unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn readiness_recheck_consumes_edge_before_subscription() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
    };
    let (a, mut b) = UnixStream::pair().unwrap();
    let a = io::Async::new(a).unwrap();
    let mut attempts = 0;
    let result = LocalExecutor::new()
        .run_until(time::timeout(
            LIMIT,
            a.read_with(|mut fd| {
                attempts += 1;
                if attempts == 1 {
                    b.write_all(b"e")?;
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                let mut buf = [0; 1];
                fd.read_exact(&mut buf)?;
                Ok(buf[0])
            }),
        ))
        .unwrap()
        .unwrap();
    assert_eq!(result, b'e');
    assert_eq!(attempts, 2);
}

#[test]
fn cancelling_or_resetting_timers_releases_every_registration() {
    let ex = LocalExecutor::new();
    let mut timers = Vec::new();
    let mut refs = Vec::new();
    struct AssertGone;
    impl Wake for AssertGone {
        fn wake(self: Arc<Self>) {
            panic!("cancelled timer fired")
        }
    }
    for _ in 0..256 {
        let counter = Arc::new(AssertGone);
        let waker = Waker::from(counter.clone());
        let mut timer = Timer::after(Duration::from_secs(3600));
        assert!(Pin::new(&mut timer)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        timers.push(timer);
        refs.push(Arc::downgrade(&counter));
    }
    for mut timer in timers.drain(..128) {
        timer.set_at(Instant::now());
        ex.run_until(timer);
    }
    drop(timers);
    assert!(refs.into_iter().all(|r| r.upgrade().is_none()));
    // No stale earliest entry may prevent the next short deadline.
    ex.run_until(Timer::after(Duration::from_millis(2)));
}

#[test]
fn expiration_drops_pending_once_and_ties_return_the_owned_value() {
    struct Tracked(Arc<AtomicUsize>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let count = Arc::new(AtomicUsize::new(0));
    let value = Tracked(count.clone());
    let ex = LocalExecutor::new();
    let first = ex
        .run_until(time::timeout(Duration::ZERO, async move { value }))
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let result = ex.run_until(time::timeout_at(Instant::now(), async move {
        pending::<()>().await;
        first
    }));
    assert!(matches!(result, Err(time::Elapsed)));
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn wrappers_store_their_future_once_and_drop_it_on_completion() {
    async fn large() {
        let bytes = [1_u8; 1000];
        ritsu::coop::yield_now().await;
        std::hint::black_box(&bytes);
    }
    let limit = size_of_val(&large()) + 200;
    assert!(size_of_val(&time::timeout(LIMIT, large())) < limit);
    assert!(size_of_val(&time::timeout_at(None, large())) < limit);
    assert!(size_of_val(&ritsu::coop::unconstrained(large())) < limit);

    LocalExecutor::new().run_until(async {
        let held = Arc::new(());
        let owner = held.clone();
        let mut limited = std::pin::pin!(time::timeout(Duration::ZERO, async move {
            pending::<()>().await;
            drop(owner);
        }));
        assert_eq!(limited.as_mut().await, Err(time::Elapsed));
        assert_eq!(Arc::strong_count(&held), 1);

        let owner = held.clone();
        let mut free = std::pin::pin!(ritsu::coop::unconstrained(std::future::poll_fn(
            move |_| std::task::Poll::Ready(Arc::strong_count(&owner))
        )));
        assert_eq!(free.as_mut().await, 2);
        assert_eq!(Arc::strong_count(&held), 1);
    });
}

// Without test-clock an absolute limit has no timer yet when the operation runs.
#[test]
fn both_limits_count_the_time_inside_the_first_poll() {
    let limit = Duration::from_millis(5);
    let slow = || {
        std::future::poll_fn(move |_| {
            std::thread::sleep(limit * 2);
            std::task::Poll::<()>::Pending
        })
    };
    let expired = std::task::Poll::Ready(Err(time::Elapsed));
    let mut cx = Context::from_waker(Waker::noop());
    let relative = std::pin::pin!(time::timeout(limit, slow()));
    assert_eq!(relative.poll(&mut cx), expired);
    let absolute = std::pin::pin!(time::timeout_at(Instant::now() + limit, slow()));
    assert_eq!(absolute.poll(&mut cx), expired);
}

#[test]
fn a_relative_limit_counts_the_first_poll() {
    // Without test-clock only this limit starts its timer before the operation.
    let mut limited = std::pin::pin!(time::timeout(
        Duration::from_millis(5),
        std::future::poll_fn(|_| {
            std::thread::sleep(Duration::from_millis(10));
            std::task::Poll::<()>::Pending
        })
    ));
    assert_eq!(
        limited
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        std::task::Poll::Ready(Err(time::Elapsed))
    );
}

#[test]
fn an_unlimited_operation_can_suspend_and_resume() {
    let future = async {
        ritsu::coop::yield_now().await;
        7
    };
    assert_eq!(
        LocalExecutor::new().run_until(time::timeout_at(None, future)),
        Ok(7)
    );
}

#[test]
fn a_refused_candidate_and_absolute_timeout() -> std::io::Result<()> {
    let local = LocalExecutor::new();
    let first = io::TcpListener::bind(([127, 0, 0, 1], 0).into())?;
    let second = io::TcpListener::bind(([127, 0, 0, 1], 0).into())?;
    let a = first.local_addr()?;
    let b = second.local_addr()?;
    let pool = ritsu::fs::FileSystem::new(1, 4)?;
    local.run_until(async {
        assert_eq!(time::timeout_at(Instant::now(), async { 7 }).await, Ok(7));
        assert_eq!(time::timeout_at(None, async { 7 }).await, Ok(7));
        assert!(time::timeout_at(Instant::now(), pending::<()>())
            .await
            .is_err());
        for (list, limit) in [
            (&[a][..], Duration::ZERO),
            (&[a][..], Duration::MAX),
            (&[][..], LIMIT),
        ] {
            assert_eq!(
                io::TcpStream::connect_any(list, limit)
                    .await
                    .err()
                    .unwrap()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
        let unavailable = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let peer = io::TcpStream::connect_any(&[unavailable, a], LIMIT).await?;
        assert_eq!(peer.peer_addr()?, a);
        let _ = first.accept().await?;
        let peer = io::TcpStream::connect_host(&pool, "127.0.0.1", b.port(), LIMIT).await?;
        assert_eq!(peer.peer_addr()?, b);
        let _ = second.accept().await?;
        Ok::<_, std::io::Error>(())
    })?;
    pool.shutdown();
    Ok(())
}

#[test]
fn graceful_close_sends_fin_before_draining_the_final_reply() {
    let ex = LocalExecutor::new();
    ex.run_until(time::timeout(LIMIT, async {
        let listener = io::TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = ex.spawn_local(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
            stream.write_all(&[1; 2049]).await.unwrap();
        });
        let client = io::TcpStream::connect(addr).await.unwrap();
        assert_eq!(
            client
                .close_gracefully(2049, Instant::now() + LIMIT)
                .await
                .unwrap(),
            2049
        );
        peer.await.unwrap();
    }))
    .unwrap();
}

#[cfg(unix)]
#[test]
fn graceful_close_detects_overflow_expiry_and_cancellation() {
    use std::io::ErrorKind;
    let ex = LocalExecutor::new();
    ex.run_until(time::timeout(LIMIT, async {
        for (sent, limit, ok) in [(0, 0, true), (1, 0, false), (3, 2, false), (2, 2, true)] {
            let (a, mut b) = io::UnixStream::pair().unwrap();
            b.write_all(&[1; 3][..sent]).await.unwrap();
            b.shutdown(std::net::Shutdown::Write).unwrap();
            let result = a.close_gracefully(limit, Instant::now() + LIMIT).await;
            if ok {
                assert_eq!(result.unwrap(), sent);
            } else {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
            }
        }
        let (a, mut b) = io::UnixStream::pair().unwrap();
        assert_eq!(
            a.close_gracefully(0, Instant::now() + Duration::from_millis(5))
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::TimedOut
        );
        assert_eq!(b.read(&mut [0]).await.unwrap(), 0);
        let (a, mut b) = io::UnixStream::pair().unwrap();
        {
            let mut closing = std::pin::pin!(a.close_gracefully(0, Instant::now() + LIMIT));
            assert!(closing
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        assert_eq!(b.read(&mut [0]).await.unwrap(), 0);
    }))
    .unwrap();
}
