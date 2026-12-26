use ritsu::{
    channel::{self, TryRecvError, TrySendError},
    sync::{AtomicWaker, Barrier, Mutex, RwLock, WaitQueue},
    LocalExecutor,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

fn once<F: Future>(mut future: Pin<&mut F>) -> Poll<F::Output> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn selection_and_replacement() {
    struct Signal(AtomicUsize);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let first = Arc::new(Signal(AtomicUsize::new(0)));
    let second = Arc::new(Signal(AtomicUsize::new(0)));
    let registration = AtomicWaker::new();
    registration.register(&Waker::from(first.clone()));
    registration.register(&Waker::from(second.clone()));
    registration.wake();
    registration.wake();
    assert_eq!(first.0.load(Ordering::Relaxed), 0);
    assert_eq!(second.0.load(Ordering::Relaxed), 1);
    let queue = WaitQueue::new();
    let a = queue.register();
    let b = queue.register();
    let mut c = std::pin::pin!(queue.register());
    drop(b);
    assert!(queue.wake_one());
    assert!(once(c.as_mut()).is_pending());
    assert_eq!(queue.wake_all(), 1);
    assert!(queue.is_empty());
    LocalExecutor::new().run_until(a);
    assert!(once(c.as_mut()).is_ready());
}

#[test]
fn mutex_forwards_selected_and_pending_cancellation() {
    let lock = Mutex::new(41);
    let guard = lock.try_lock().unwrap();
    let mut first = Box::pin(lock.lock());
    let mut middle = Box::pin(lock.lock());
    let mut last = Box::pin(lock.lock());
    for next in [&mut first, &mut middle, &mut last] {
        assert!(once(next.as_mut()).is_pending())
    }
    drop(middle);
    drop(guard);
    assert!(lock.try_lock().is_none());
    drop(first);
    assert!(lock.try_lock().is_none());
    let mut last = LocalExecutor::new().run_until(last);
    *last += 1;
    drop(last);
    assert_eq!(*lock.try_lock().unwrap(), 42);
}

#[test]
fn writer_holds_turn_and_cancel_opens_it() {
    let lock = RwLock::new(10);
    let a = lock.try_read().unwrap();
    let b = lock.try_read().unwrap();
    assert!(lock.try_write().is_none());
    let mut writer = Box::pin(lock.write());
    assert!(once(writer.as_mut()).is_pending());
    assert!(lock.try_read().is_none());
    drop(writer);
    assert!(lock.try_read().is_some());
    let mut writer = Box::pin(lock.write());
    assert!(once(writer.as_mut()).is_pending());
    drop(a);
    assert!(once(writer.as_mut()).is_pending());
    drop(b);
    let mut writer = LocalExecutor::new().run_until(writer);
    *writer = 20;
    assert!(lock.try_read().is_none());
    drop(writer);
    assert_eq!(*lock.try_read().unwrap(), 20);
}

#[test]
fn lock_across_yield_and_remote_contention() {
    let lock = Arc::new(Mutex::new(0));
    std::thread::scope(|s| {
        for _ in 0..4 {
            let lock = lock.clone();
            s.spawn(move || {
                let ex = LocalExecutor::new();
                ex.run_until(async {
                    for _ in 0..256 {
                        let mut guard = lock.lock().await;
                        let was = *guard;
                        ritsu::coop::yield_now().await;
                        *guard = was + 1;
                    }
                });
            });
        }
    });
    assert_eq!(*lock.try_lock().unwrap(), 1024);
}

#[test]
fn barrier_withdrawal_does_not_count_for_next_round() {
    let barrier = Barrier::new(2);
    for _ in 0..4 {
        let mut cancelled = Box::pin(barrier.wait());
        assert!(once(cancelled.as_mut()).is_pending());
        drop(cancelled);
        let mut first = Box::pin(barrier.wait());
        assert!(once(first.as_mut()).is_pending());
        let ex = LocalExecutor::new();
        assert!(ex.run_until(barrier.wait()).is_leader());
        assert!(!ex.run_until(first).is_leader());
    }
}

#[test]
fn spsc_mpsc_fifo_and_drain() {
    let (mut tx, mut rx) = channel::spsc::bounded(1);
    tx.try_send(1).unwrap();
    assert_eq!(tx.try_send(2), Err(TrySendError::Full(2)));
    assert!(rx.close());
    assert!(!tx.close());
    assert_eq!(tx.try_send(3), Err(TrySendError::Closed(3)));
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));

    let (tx, mut rx) = channel::mpsc::unbounded();
    let mut seen = [0; 4];
    std::thread::scope(|s| {
        for id in 0..4 {
            let tx = tx.clone();
            s.spawn(move || {
                for i in 0..256 {
                    tx.try_send((id, i)).unwrap()
                }
            });
        }
        drop(tx);
        while let Ok((id, i)) = rx.recv_blocking() {
            assert_eq!(seen[id], i);
            seen[id] += 1;
        }
    });
    assert_eq!(seen, [256; 4]);
}

#[test]
fn cancelled_send_receive_and_disconnect_drop_once() {
    let ex = LocalExecutor::new();
    let (tx, rx) = channel::bounded(1);
    let marker = Arc::new(());
    tx.try_send(marker.clone()).unwrap();
    let mut send = Box::pin(tx.send(marker.clone()));
    assert!(once(send.as_mut()).is_pending());
    assert_eq!(Arc::strong_count(&marker), 3);
    drop(send);
    drop(rx.try_recv().unwrap());
    let mut receive = Box::pin(rx.recv());
    assert!(once(receive.as_mut()).is_pending());
    drop(receive);
    ex.run_until(tx.send(marker.clone())).unwrap();
    assert!(tx.close());
    drop(rx);
    assert_eq!(Arc::strong_count(&marker), 1);
}

#[test]
fn capacity_one_broadcast_and_unique_delivery() {
    let (tx, rx) = channel::mpmc::bounded(1);
    std::thread::scope(|s| {
        let mut consumers = Vec::new();
        for _ in 0..3 {
            let rx = rx.clone();
            consumers.push(s.spawn(move || {
                let ex = LocalExecutor::new();
                let mut all = Vec::new();
                while let Ok(v) = ex.run_until(rx.recv()) {
                    all.push(v);
                }
                all
            }));
        }
        for n in 0..4 {
            let tx = tx.clone();
            s.spawn(move || {
                let ex = LocalExecutor::new();
                for i in 0..128 {
                    ex.run_until(tx.send(n * 128 + i)).unwrap();
                }
            });
        }
        drop(tx);
        drop(rx);
        let mut seen: Vec<_> = consumers
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..512).collect::<Vec<_>>());
    });
}
