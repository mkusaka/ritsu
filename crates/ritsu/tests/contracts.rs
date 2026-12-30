//! Public limits and edge cases shared by the two migration guides.
use ritsu::{
    blocking::Pool,
    channel::{self, actor, broadcast, mpsc, oneshot, pipe, priority, spsc},
    fs::FileSystem,
    io::{BufReader, BufferPool},
    supervisor::{ChildSpec, Restart, Supervisor},
    sync::CancellationToken,
    time::{timeout, Interval, MissedTick, RateLimiter},
    LocalExecutor, Runtime,
};
use std::{
    future::pending,
    io::ErrorKind,
    panic::{catch_unwind, AssertUnwindSafe},
    time::Duration,
};

#[test]
fn recursive_entry_panics_without_poisoning_the_executor() {
    let ex = LocalExecutor::new();
    for spin in [false, true] {
        let result = catch_unwind(AssertUnwindSafe(|| {
            ex.run_until(async {
                if spin {
                    ex.run_until_with_spin_budget(async {}, 1);
                } else {
                    ex.run_until(async {});
                }
            });
        }));
        assert!(result.is_err());
        assert_eq!(ex.run_until(async { 42 }), 42);
    }
}

#[test]
fn restart_callback_panic_drops_the_other_child() {
    let group = Supervisor::new(CancellationToken::new()).on_restart(|_, _| panic!("restart"));
    let (tx, rx) = oneshot::channel::<()>();
    let mut sender = Some(tx);
    let spec = ChildSpec::new(Restart::OnFailure);
    group.add(spec, move |_| {
        let guard = sender.take().unwrap();
        async move {
            let _guard = guard;
            pending().await
        }
    });
    group.add(spec, |_| async { Err(()) });
    let ex = LocalExecutor::new();
    let panic = catch_unwind(AssertUnwindSafe(|| ex.run_until(group.run()))).unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"restart"));
    assert_eq!(
        ex.run_until(timeout(Duration::from_secs(5), rx)),
        Ok(Err(oneshot::Closed))
    );
}

#[test]
fn ordered_set_skips_a_panicking_child() {
    let mut set = ritsu::future::OrderedSet::new(2.try_into().unwrap());
    for n in [0, 1] {
        assert!(set
            .try_push(async move {
                assert_ne!(n, 0);
                n
            })
            .is_ok());
    }
    let ex = LocalExecutor::new();
    assert_eq!(set.len(), 2);
    assert!(catch_unwind(AssertUnwindSafe(|| ex.run_until(set.next()))).is_err());
    assert_eq!(set.len(), 1);
    assert_eq!(
        ex.run_until(timeout(Duration::from_secs(5), set.next())),
        Ok(Some(1))
    );
    assert!(set.is_empty());
}

#[test]
fn default_slots_are_per_worker() {
    let rt = Runtime::builder().workers(2).build().unwrap();
    let spawner = rt.spawner();
    for worker in 0..2 {
        for _ in 0..1024 {
            spawner.spawn_on(worker, pending::<()>()).unwrap().detach();
        }
        assert!(spawner
            .spawn_on(worker, pending::<()>())
            .err()
            .unwrap()
            .is_full());
    }
    rt.shutdown();
}

#[test]
fn supervisor_defaults_and_cooperative_budget() {
    assert_eq!(ritsu::coop::DEFAULT_BUDGET, 64);
    let spec = ChildSpec::new(Restart::OnFailure);
    assert_eq!(spec.limit, None);
    assert_eq!(spec.backoff.initial, Duration::from_millis(100));
    assert_eq!(spec.backoff.factor, 2);
    assert_eq!(spec.backoff.cap, Duration::from_secs(10));
    assert_eq!(spec.healthy_after, Duration::from_secs(60));
    assert_eq!(spec.grace, Some(Duration::from_secs(60)));
    assert_eq!(spec.cleanup, Some(Duration::from_secs(5)));
}

#[test]
fn private_services_reject_either_zero_dimension() {
    for (threads, capacity) in [(0, 1), (1, 0)] {
        assert_eq!(
            Pool::new(threads, capacity).err().unwrap().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            FileSystem::new(threads, capacity).err().unwrap().kind(),
            ErrorKind::InvalidInput
        );
    }
}

#[cfg(feature = "diagnostics")]
#[test]
fn nested_labels_restore_the_enclosing_name() {
    use ritsu::{diagnostics::instrument, internal::Labels};
    let labels = Labels::default();
    labels.publish();
    let inner = async { assert_eq!(labels.innermost(), Some("inner")) };
    let outer = async {
        instrument("inner", inner, |_, _| {}).await;
        assert_eq!(labels.innermost(), Some("outer"));
    };
    LocalExecutor::new().run_until(instrument("outer", outer, |_, _| {}));
    assert_eq!(labels.innermost(), None);
}

#[cfg(all(unix, feature = "signal"))]
#[test]
fn forbidden_signals_return_invalid_input() {
    use ritsu::signal::{Signal, SignalKind};
    use signal_hook::consts::{SIGFPE, SIGILL, SIGKILL, SIGSEGV, SIGSTOP};
    for number in [SIGKILL, SIGSTOP, SIGILL, SIGFPE, SIGSEGV] {
        let kind = SignalKind::from_raw(number);
        assert_eq!(kind.as_raw(), number);
        assert_eq!(
            Signal::new(kind).err().unwrap().kind(),
            ErrorKind::InvalidInput
        );
    }
}

#[cfg(unix)]
#[test]
fn multicast_defaults_and_invalid_groups() {
    use ritsu::io::UdpSocket;
    use std::net::{Ipv4Addr, Ipv6Addr};
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    assert_eq!(socket.multicast_ttl_v4().unwrap(), 1);
    if let Ok(socket) = UdpSocket::bind((Ipv6Addr::LOCALHOST, 0).into()) {
        assert!(socket.join_multicast_v6(Ipv6Addr::LOCALHOST, 0).is_err());
        assert!(socket.leave_multicast_v6(Ipv6Addr::LOCALHOST, 0).is_err());
    }
}

#[cfg(all(unix, feature = "process"))]
#[test]
fn child_directory_and_environment_follow_the_builder() {
    let mut cmd = ritsu::process::Command::new("/bin/sh");
    cmd.env("BEFORE", "discarded").env_clear().current_dir("/");
    cmd.as_std_mut().env("AFTER", "kept");
    cmd.env("REMOVED", "discarded").env_remove("REMOVED");
    cmd.args(["-c", "printf '%s:%s:' \"$BEFORE$REMOVED\" \"$AFTER\"; pwd"]);
    let output = LocalExecutor::new().run_until(cmd.output()).unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b":kept:/\n");
}

#[test]
fn channels_reject_reserved_capacities() {
    for n in [0, usize::MAX] {
        assert!(catch_unwind(|| channel::bounded::<()>(n)).is_err());
        assert!(catch_unwind(|| mpsc::bounded::<()>(n)).is_err());
        assert!(catch_unwind(|| spsc::bounded::<()>(n)).is_err());
        assert!(catch_unwind(|| actor::bounded::<(), ()>(n)).is_err());
    }
    assert!(catch_unwind(|| priority::bounded::<()>(0)).is_err());
    assert!(catch_unwind(|| broadcast::channel::<()>(0)).is_err());
    assert!(catch_unwind(|| pipe::pipe(0)).is_err());
}

#[test]
fn buffer_sizes_fail_before_allocation() {
    for (count, size) in [(0, 1), (1, 0), (2, usize::MAX)] {
        assert_eq!(
            BufferPool::new(count, size).err().unwrap().kind(),
            ErrorKind::InvalidInput
        );
    }
    for (size, kind) in [(0, ErrorKind::InvalidInput), (usize::MAX, ErrorKind::Other)] {
        let (source, _writer) = pipe::pipe(1);
        assert_eq!(
            BufReader::with_capacity(size, source).err().unwrap().kind(),
            kind
        );
    }
}

#[test]
fn tick_policy_and_zero_periods() {
    assert_eq!(MissedTick::default(), MissedTick::Burst);
    assert_eq!(
        Interval::new(Duration::ZERO).err().unwrap().kind(),
        ErrorKind::InvalidInput
    );
    assert!(catch_unwind(|| RateLimiter::new(1.try_into().unwrap(), Duration::ZERO)).is_err());
}

#[test]
fn graceful_shutdown_panics_on_its_own_worker_and_closes_admission() {
    let rt = Runtime::new(1, 2).unwrap();
    let spawner = rt.spawner();
    let task = spawner
        .spawn(async move { rt.shutdown_graceful(Duration::ZERO, Duration::ZERO) })
        .unwrap();
    assert!(LocalExecutor::new().run_until(task).unwrap_err().is_panic());
    assert!(spawner.spawn(async {}).err().unwrap().is_closed());
}

#[test]
fn blocking_batches_reject_nonempty_destinations() {
    let (tx, rx) = channel::bounded(1);
    tx.try_send(2).unwrap();
    assert!(catch_unwind(|| rx.recv_batch_blocking(&mut [1].into())).is_err());
    assert_eq!(rx.try_recv(), Ok(2));
    let (tx, mut rx) = mpsc::bounded(1);
    tx.try_send(2).unwrap();
    assert!(catch_unwind(std::panic::AssertUnwindSafe(
        || rx.recv_batch_blocking(&mut [1].into())
    ))
    .is_err());
    assert_eq!(rx.try_recv(), Ok(2));
}

#[test]
fn completed_queue_permit_and_timeout_futures_reject_another_poll() {
    fn check(future: impl std::future::Future) {
        let mut f = std::pin::pin!(future);
        let ex = LocalExecutor::new();
        drop(ex.run_until(f.as_mut()));
        assert!(catch_unwind(std::panic::AssertUnwindSafe(|| ex.run_until(f))).is_err());
    }
    let (tx, rx) = channel::bounded(1);
    check(tx.send(1));
    check(rx.recv());
    let (mut tx, mut rx) = spsc::bounded(1);
    check(tx.send(1));
    check(rx.recv());
    let slots = ritsu::sync::Semaphore::new(1);
    check(slots.acquire());
    assert_eq!(slots.available_permits(), 1);
    check(timeout(Duration::ZERO, async {}));
    check(timeout(Duration::ZERO, pending::<()>()));
}

#[test]
fn oneshot_after_completion_is_closed_even_after_success() {
    for sent in [false, true] {
        let (tx, mut rx) = oneshot::channel();
        if sent {
            tx.send(42).unwrap();
        } else {
            drop(tx);
        }
        LocalExecutor::new().run_until(async {
            assert_eq!(
                (&mut rx).await,
                if sent { Ok(42) } else { Err(oneshot::Closed) }
            );
            assert_eq!(rx.await, Err(oneshot::Closed));
        });
    }
}

#[test]
fn endpoint_state_tracks_admission_removal_and_close() {
    let (tx, rx) = priority::bounded(1);
    assert!(tx.is_empty() && rx.is_empty());
    tx.try_send(7, 42).unwrap();
    assert_eq!((tx.len(), rx.len()), (1, 1));
    assert!(tx.is_full() && rx.is_full());
    let full = tx.try_send(1, 9).unwrap_err();
    assert!(full.is_full() && !full.is_closed());
    assert_eq!(full.into_inner(), 9);
    assert_eq!(rx.try_recv(), Ok((7, 42)));
    assert!(!tx.is_full() && !rx.is_full());
    rx.close();
    let failed = LocalExecutor::new().run_until(tx.send(1, 10)).unwrap_err();
    assert_eq!(failed.into_inner(), 10);

    let (plain, receiver) = channel::bounded(1);
    drop(receiver);
    assert_eq!(plain.try_send(11).unwrap_err().into_inner(), 11);
    assert_eq!(
        LocalExecutor::new()
            .run_until(plain.send(12))
            .unwrap_err()
            .into_inner(),
        12
    );

    let (tx, rx) = channel::rendezvous::channel::<()>();
    assert!(!tx.is_closed() && !rx.is_closed());
    assert!(tx.close());
    assert!(tx.is_closed() && rx.is_closed());
    assert!(!rx.close());

    let (tx, rx) = channel::watch::channel(0);
    let other = tx.subscribe();
    assert_eq!(tx.receiver_count(), 2);
    drop((rx, other));
    assert_eq!(tx.receiver_count(), 0);
}

#[test]
fn closed_pool_returns_the_unrun_job() {
    let pool = Pool::new(1, 1).unwrap();
    LocalExecutor::new().run_until(pool.drain()).unwrap();
    let rejected = pool.submit(|| 42).err().unwrap();
    assert!(rejected.is_closed() && !rejected.is_full());
    assert_eq!(rejected.into_inner()(), 42);
}

#[test]
fn keyed_poll_visits_each_self_waking_child_at_most_once_per_turn() {
    use std::{
        cell::Cell,
        future::poll_fn,
        task::{Context, Poll, Waker},
    };
    let polls = Cell::new(0);
    let mut set = ritsu::future::FutureSet::new();
    let key = set.push(poll_fn(|cx| {
        polls.set(polls.get() + 1);
        if polls.get() == 1 {
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(42)
        }
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(set.poll_next_with_key(&mut cx).is_pending());
    assert_eq!(polls.get(), 1);
    assert_eq!(
        set.poll_next_with_key(&mut cx),
        Poll::Ready(Some((key, 42)))
    );
    assert_eq!(set.poll_next_with_key(&mut cx), Poll::Ready(None));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn udp_adoption_peek_and_connected_peer() -> std::io::Result<()> {
    use ritsu::io::UdpSocket;
    use rustix::fs::{fcntl_getfl, OFlags};
    let raw = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let duplicate = raw.try_clone()?;
    let receiver = UdpSocket::from_std(raw)?;
    let mut byte = [0];
    assert!(fcntl_getfl(&duplicate)?.contains(OFlags::NONBLOCK));
    receiver.set_recv_buffer_size(8192)?;
    receiver.set_send_buffer_size(8192)?;
    assert!(receiver.recv_buffer_size()? > 0 && receiver.send_buffer_size()? > 0);
    receiver.set_ttl(7)?;
    assert_eq!(receiver.ttl()?, 7);
    assert!(receiver.take_error()?.is_none());
    let sender = std::net::UdpSocket::bind("127.0.0.1:0")?;
    receiver.connect(sender.local_addr()?)?;
    assert_eq!(receiver.peer_addr()?, sender.local_addr()?);
    sender.send_to(b"ab", receiver.local_addr()?)?;
    LocalExecutor::new().run_until(async {
        assert_eq!(
            receiver.peek_from(&mut byte).await?,
            (1, sender.local_addr()?)
        );
        assert_eq!(byte, *b"a");
        let mut pair = [0; 2];
        assert_eq!(receiver.peek(&mut pair).await?, 2);
        assert_eq!(pair, *b"ab");
        assert_eq!(receiver.recv(&mut pair).await?, 2);
        Ok::<_, std::io::Error>(())
    })?;
    assert!(fcntl_getfl(receiver.into_std()?)?.contains(OFlags::NONBLOCK));
    Ok(())
}
