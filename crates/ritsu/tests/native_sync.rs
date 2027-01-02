use ritsu::{
    channel::{self, TryRecvError, TrySendError},
    internal::{AtomicWaker, WaitQueue},
    sync::{Barrier, Mutex, RwLock},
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

fn once<F: Future + ?Sized>(mut future: Pin<&mut F>) -> Poll<F::Output> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

fn rejects_repoll<F: Future>(future: Pin<&mut F>) {
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| once(future))).is_err());
}

// Stop before polling, after registration, refresh, selection or collection.
fn drop_at_cut<F: Future, G>(future: F, blocker: G, cut: usize, busy: impl Fn()) {
    let mut future = Box::pin(future);
    for _ in 0..cut.min(2) {
        assert!(once(future.as_mut()).is_pending());
    }
    if cut < 3 {
        drop(future);
        busy();
        drop(blocker);
        return;
    }
    drop(blocker);
    busy();
    if cut == 4 {
        let Poll::Ready(guard) = once(future.as_mut()) else {
            panic!("lost grant")
        };
        rejects_repoll(future.as_mut());
        drop(future);
        busy();
        drop(guard);
    }
}

#[test]
fn one_loan_at_each_poll_cut() {
    for cut in 0..=4 {
        let pool = ritsu::sync::Semaphore::new(1);
        drop_at_cut(pool.acquire(), pool.try_acquire().unwrap(), cut, || {
            assert_eq!(pool.available_permits(), 0)
        });
        assert_eq!(pool.available_permits(), 1);
        let lock = Mutex::new(17);
        drop_at_cut(lock.lock(), lock.try_lock().unwrap(), cut, || {
            assert!(lock.try_lock().is_none())
        });
        assert_eq!(*lock.try_lock().unwrap(), 17);
        let rw = RwLock::new(19);
        drop_at_cut(rw.read(), rw.try_write().unwrap(), cut, || {
            assert!(rw.try_write().is_none())
        });
        assert_eq!(*rw.try_write().unwrap(), 19);
        drop_at_cut(rw.write(), rw.try_read().unwrap(), cut, || {
            assert!(rw.try_write().is_none())
        });
        assert_eq!(*rw.try_write().unwrap(), 19);
    }
}

#[test]
fn exclusive_payload_at_each_poll_cut() {
    for cut in 0..=4 {
        let (mut tx, mut rx) = channel::spsc::bounded(1);
        let original = Arc::new(());
        tx.try_send(Arc::new(())).unwrap();
        let mut send = Box::pin(tx.send(original.clone()));
        for _ in 0..cut.min(2) {
            assert!(once(send.as_mut()).is_pending());
        }
        if cut >= 3 {
            assert!(!Arc::ptr_eq(&original, &rx.try_recv().unwrap()));
        }
        if cut == 4 {
            assert!(matches!(once(send.as_mut()), Poll::Ready(Ok(()))));
            assert!(Arc::ptr_eq(&original, &rx.try_recv().unwrap()));
            rejects_repoll(send.as_mut());
        }
        drop(send);
        assert_eq!(Arc::strong_count(&original), 1);
        if cut < 3 {
            assert!(!Arc::ptr_eq(&original, &rx.try_recv().unwrap()));
        }
        assert!(rx.try_recv().is_err());

        let (mut tx, mut rx) = channel::spsc::bounded(1);
        let mut recv = Box::pin(rx.recv());
        for _ in 0..cut.min(2) {
            assert!(once(recv.as_mut()).is_pending());
        }
        if cut >= 3 {
            tx.try_send(1).unwrap();
        }
        if cut == 4 {
            assert_eq!(once(recv.as_mut()), Poll::Ready(Ok(1)));
            tx.try_send(2).unwrap();
            rejects_repoll(recv.as_mut());
        }
        drop(recv);
        if cut < 3 {
            tx.try_send(1).unwrap();
        }
        assert_eq!(rx.try_recv(), Ok(if cut == 4 { 2 } else { 1 }));
    }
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
fn capacity_one_contention_and_unique_delivery() {
    let (tx, rx) = channel::bounded(1);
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

#[test]
fn selected_channel_cancellation_forwards_one_retry() {
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let a = Arc::new(Count(AtomicUsize::new(0)));
    let b = Arc::new(Count(AtomicUsize::new(0)));
    let wa = Waker::from(a.clone());
    let wb = Waker::from(b.clone());
    let mut ca = Context::from_waker(&wa);
    let mut cb = Context::from_waker(&wb);
    let (tx, rx) = channel::bounded(1);
    let mut first = Box::pin(rx.recv());
    let mut second = std::pin::pin!(rx.recv());
    assert!(first.as_mut().poll(&mut ca).is_pending());
    assert!(second.as_mut().poll(&mut cb).is_pending());
    assert!(first.as_mut().poll(&mut ca).is_pending());
    tx.try_send(20).unwrap();
    assert_eq!(a.0.load(Ordering::Relaxed), 1);
    assert_eq!(b.0.load(Ordering::Relaxed), 0);
    drop(first);
    assert_eq!(b.0.load(Ordering::Relaxed), 1);
    assert_eq!(second.as_mut().poll(&mut cb), Poll::Ready(Ok(20)));
    tx.try_send(21).unwrap();
    let mut first = Box::pin(tx.send(22));
    let mut second = std::pin::pin!(tx.send(23));
    assert!(first.as_mut().poll(&mut ca).is_pending());
    assert!(second.as_mut().poll(&mut cb).is_pending());
    assert_eq!(rx.recv_blocking(), Ok(21));
    assert_eq!(a.0.load(Ordering::Relaxed), 2);
    assert_eq!(b.0.load(Ordering::Relaxed), 1);
    drop(first);
    assert_eq!(b.0.load(Ordering::Relaxed), 2);
    assert_eq!(second.as_mut().poll(&mut cb), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(23));
}

#[test]
fn draining_a_full_batch_services_each_waiter_even_after_withdrawal() {
    let (tx, rx) = channel::bounded(3);
    for n in 0..3 {
        tx.try_send(n).unwrap();
    }
    let mut first = Box::pin(tx.send(3));
    let mut second = Box::pin(tx.send(4));
    let mut third = Box::pin(tx.send(5));
    for f in [&mut first, &mut second, &mut third] {
        assert!(once(f.as_mut()).is_pending());
    }
    assert_eq!(rx.recv_blocking(), Ok(0));
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(rx.try_recv(), Ok(2));
    assert!(once(third.as_mut()).is_pending());
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(())));
    drop(second);
    assert_eq!(once(third.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(3));
    assert_eq!(rx.try_recv(), Ok(5));
}

#[test]
fn fifo_holes_across_nodes_keep_replacement_ownership() {
    struct Mark(usize, Arc<std::sync::Mutex<Vec<usize>>>);
    impl Wake for Mark {
        fn wake(self: Arc<Self>) {
            self.1.lock().unwrap().push(self.0);
        }
    }
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let queue = WaitQueue::new();
    let mut live = Vec::new();
    for n in 0..257 {
        let mut future = Box::pin(queue.register());
        for label in [usize::MAX, n] {
            let waker = Waker::from(Arc::new(Mark(label, log.clone())));
            assert!(future
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        if n % 5 != 0 {
            live.push((n, future));
        }
    }
    for (n, mut future) in live {
        assert!(queue.wake_one());
        assert_eq!(log.lock().unwrap().pop(), Some(n));
        assert!(once(future.as_mut()).is_ready());
    }
    assert!(log.lock().unwrap().is_empty());
    assert!(!queue.wake_one());
}

#[test]
fn replaced_observer_can_reenter_selection_from_its_destructor() {
    struct Reselect(WaitQueue);
    impl Wake for Reselect {
        fn wake(self: Arc<Self>) {
            panic!("obsolete waker received the notification")
        }
    }
    impl Drop for Reselect {
        fn drop(&mut self) {
            assert!(self.0.wake_one());
        }
    }
    let queue = WaitQueue::new();
    let mut wait = std::pin::pin!(queue.register());
    let waker = Waker::from(Arc::new(Reselect(queue.clone())));
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(waker);
    assert!(once(wait.as_mut()).is_pending());
    assert!(once(wait.as_mut()).is_ready());
    assert!(queue.is_empty());
}

#[test]
fn channel_close_finishes_notifying_peers_after_callback_panic() {
    struct Probe(AtomicUsize);
    impl Wake for Probe {
        fn wake(self: Arc<Self>) {
            if self.0.fetch_add(1, Ordering::Relaxed) == 0 {
                panic!("first callback");
            }
        }
    }
    let (tx, rx) = channel::bounded::<u8>(1);
    let counter = Arc::new(Probe(AtomicUsize::new(0)));
    let waker = Waker::from(counter.clone());
    let mut waiting = std::array::from_fn::<_, 3, _>(|_| Box::pin(rx.recv()));
    for listener in &mut waiting {
        assert!(listener
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
    }
    assert!(std::panic::catch_unwind(|| tx.close()).is_err());
    assert_eq!(counter.0.load(Ordering::Relaxed), 3);
    for listener in &mut waiting {
        assert!(matches!(once(listener.as_mut()), Poll::Ready(Err(_))));
    }
    assert!(!tx.close());
}

#[test]
fn selected_writer_losing_a_race_keeps_its_place() {
    let (tx, rx) = channel::bounded(1);
    tx.try_send(0).unwrap();
    let mut first = std::pin::pin!(tx.send(1));
    let mut second = std::pin::pin!(tx.send(2));
    assert!(once(first.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    assert_eq!(rx.try_recv(), Ok(0));
    tx.try_send(3).unwrap();
    assert!(once(first.as_mut()).is_pending());
    assert_eq!(rx.try_recv(), Ok(3));
    // The free slot is now set aside for the first sender.
    assert_eq!(tx.try_send(4), Err(TrySendError::Full(4)));
    assert!(once(std::pin::pin!(tx.send(5))).is_pending());
    assert!(once(second.as_mut()).is_pending());
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(2));
}

#[test]
fn selected_reader_losing_a_race_keeps_its_place() {
    let (tx, rx) = channel::bounded(2);
    let mut first = std::pin::pin!(rx.recv());
    let mut second = std::pin::pin!(rx.recv());
    assert!(once(first.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    tx.try_send(1).unwrap();
    assert_eq!(rx.try_recv(), Ok(1));
    assert!(once(first.as_mut()).is_pending());
    tx.try_send(2).unwrap();
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    assert!(once(std::pin::pin!(rx.recv())).is_pending());
    // A second value is free for anyone.
    tx.try_send(3).unwrap();
    assert_eq!(rx.try_recv(), Ok(2));
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(3)));
    assert!(once(second.as_mut()).is_pending());
    tx.try_send(4).unwrap();
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(4)));
}

#[test]
fn competing_callers_overtake_a_waiter_at_most_once() {
    let (tx, rx) = channel::bounded(1);
    tx.try_send(0).unwrap();
    let mut waiting = std::pin::pin!(tx.send(1));
    assert!(once(waiting.as_mut()).is_pending());
    let mut overtaken = 0;
    for _ in 0..100 {
        rx.try_recv().unwrap();
        overtaken += usize::from(tx.try_send(2).is_ok());
        if once(waiting.as_mut()).is_ready() {
            break;
        }
    }
    assert_eq!(overtaken, 1);
    assert_eq!(rx.try_recv(), Ok(1));

    let mut waiting = std::pin::pin!(rx.recv());
    assert!(once(waiting.as_mut()).is_pending());
    let mut overtaken = 0;
    for _ in 0..100 {
        tx.try_send(3).unwrap();
        overtaken += usize::from(rx.try_recv().is_ok());
        if once(waiting.as_mut()).is_ready() {
            break;
        }
    }
    assert_eq!(overtaken, 1);
}

#[test]
fn an_older_loser_receives_the_retry_of_a_newer_one() {
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut observed = Context::from_waker(&waker);
    let (tx, rx) = channel::bounded(1);
    tx.try_send(0).unwrap();
    let mut old = std::pin::pin!(tx.send(1));
    let mut new = Box::pin(tx.send(2));
    assert!(old.as_mut().poll(&mut observed).is_pending());
    assert!(once(new.as_mut()).is_pending());
    // Select both before either polls, then let both lose.
    rx.try_recv().unwrap();
    tx.try_send(0).unwrap();
    rx.try_recv().unwrap();
    tx.try_send(0).unwrap();
    assert!(old.as_mut().poll(&mut observed).is_pending());
    rx.try_recv().unwrap();
    assert_eq!(count.0.load(Ordering::Relaxed), 2);
    // The newer sender owns a retry too, but the slot is not for it.
    assert!(once(new.as_mut()).is_pending());
    assert_eq!(old.as_mut().poll(&mut observed), Poll::Ready(Ok(())));
    rx.try_recv().unwrap();
    // Dropping an overdue sender gives up its reservation.
    drop(new);
    tx.try_send(9).unwrap();
}

#[test]
fn dropping_an_overdue_reader_releases_its_value_to_a_blocked_thread() {
    let (tx, rx) = channel::bounded(1);
    let mut overdue = Box::pin(rx.recv());
    assert!(once(overdue.as_mut()).is_pending());
    tx.try_send(1).unwrap();
    assert_eq!(rx.try_recv(), Ok(1));
    assert!(once(overdue.as_mut()).is_pending());
    tx.try_send(2).unwrap();
    std::thread::scope(|scope| {
        let (done, wait) = std::sync::mpsc::channel();
        let rx = &rx;
        scope.spawn(move || done.send(rx.recv_blocking()).unwrap());
        assert!(wait
            .recv_timeout(std::time::Duration::from_millis(20))
            .is_err());
        drop(overdue);
        let value = wait.recv_timeout(std::time::Duration::from_secs(10));
        // Release the thread before asserting.
        tx.close();
        assert_eq!(value, Ok(Ok(2)));
    });
}

#[test]
fn mixed_waiting_and_competing_callers_deliver_every_value() {
    let (tx, rx) = channel::bounded(2);
    let count = 2_000;
    let all = std::thread::scope(|s| {
        let mut receivers = Vec::new();
        for id in 0..4 {
            let rx = rx.clone();
            receivers.push(s.spawn(move || {
                let ex = LocalExecutor::new();
                let mut seen = Vec::new();
                loop {
                    let value = match id {
                        0 => rx.recv_blocking(),
                        1 => match rx.try_recv() {
                            Ok(value) => Ok(value),
                            Err(TryRecvError::Closed) => break,
                            Err(TryRecvError::Empty) => {
                                std::thread::yield_now();
                                continue;
                            }
                        },
                        _ => {
                            // Abandon some waits, including selected ones.
                            let mut wait = Box::pin(rx.recv());
                            match once(wait.as_mut()) {
                                Poll::Ready(value) => value,
                                Poll::Pending if seen.len() % 3 == 0 => {
                                    drop(wait);
                                    ex.run_until(rx.recv())
                                }
                                Poll::Pending => ex.run_until(wait),
                            }
                        }
                    };
                    match value {
                        Ok(value) => seen.push(value),
                        Err(_) => break,
                    }
                }
                seen
            }));
        }
        for id in 0..3 {
            let tx = tx.clone();
            s.spawn(move || {
                let ex = LocalExecutor::new();
                for n in 0..count {
                    let mut value = id * count + n;
                    if id == 0 {
                        while let Err(e) = tx.try_send(value) {
                            value = e.into_inner();
                            std::thread::yield_now();
                        }
                    } else {
                        ex.run_until(tx.send(value)).unwrap();
                    }
                }
            });
        }
        drop(tx);
        let mut all: Vec<_> = receivers
            .into_iter()
            .flat_map(|r| r.join().unwrap())
            .collect();
        all.sort_unstable();
        all
    });
    assert_eq!(all, (0..3 * count).collect::<Vec<_>>());
}

#[test]
fn last_consumer_discards_only_the_undrained_suffix_after_graceful_close() {
    struct Item(channel::Sender<Item>, Arc<AtomicUsize>);
    impl Drop for Item {
        fn drop(&mut self) {
            // Reentry would deadlock if retirement ran under the queue mutex.
            assert!(self.0.is_closed());
            self.1.fetch_add(1, Ordering::Relaxed);
        }
    }
    let count = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = channel::bounded(4);
    let last = rx.clone();
    for _ in 0..4 {
        assert!(tx.try_send(Item(tx.clone(), count.clone())).is_ok());
    }
    assert!(tx.close());
    drop(rx.try_recv().unwrap());
    drop(rx);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    drop(last);
    assert_eq!(count.load(Ordering::Relaxed), 4);
    assert!(tx.is_empty());
}

#[test]
fn inline_endpoint_groups_fit_one_pointer_and_retain_close_semantics() {
    use std::mem::size_of;
    assert_eq!(
        size_of::<channel::SingleSender<usize>>(),
        size_of::<usize>()
    );
    assert_eq!(
        size_of::<channel::SingleReceiver<usize>>(),
        size_of::<usize>()
    );
    let (mut tx, mut rx) = channel::spsc::unbounded();
    tx.try_send(1).unwrap();
    drop(tx);
    assert!(rx.is_closed());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));

    let (tx, mut rx) = channel::mpsc::unbounded();
    let last = tx.clone();
    drop(tx);
    assert!(!rx.is_closed());
    last.try_send(2).unwrap();
    assert_eq!(rx.try_recv(), Ok(2));
    last.try_send(3).unwrap();
    drop(rx);
    assert!(last.is_closed());
    assert!(last.is_empty());
    assert_eq!(last.try_send(4), Err(TrySendError::Closed(4)));
}

#[test]
#[should_panic(expected = "invalid bounded capacity")]
fn spsc_rejects_zero_capacity() {
    drop(channel::spsc::bounded::<u8>(0));
}

#[test]
#[should_panic(expected = "invalid bounded capacity")]
fn mpsc_rejects_reserved_unbounded_sentinel() {
    drop(channel::mpsc::bounded::<u8>(usize::MAX));
}

#[test]
fn detached_observer_can_install_a_successor_from_wake_or_drop() {
    struct Reenter {
        slot: std::sync::Weak<AtomicWaker>,
        successor: Waker,
        on_drop: bool,
        fail: bool,
    }
    impl Reenter {
        fn replace(&self) {
            self.slot.upgrade().unwrap().register(&self.successor);
            if self.fail {
                panic!("after replacement");
            }
        }
    }
    impl Drop for Reenter {
        fn drop(&mut self) {
            if self.on_drop {
                self.replace();
            }
        }
    }
    impl Wake for Reenter {
        fn wake(self: Arc<Self>) {
            assert!(!self.on_drop);
            self.replace();
        }
    }
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    for (on_drop, fail) in [(true, false), (false, false), (true, true), (false, true)] {
        let slot = Arc::new(AtomicWaker::new());
        let target = Arc::new(Count(AtomicUsize::new(0)));
        slot.register(&Waker::from(Arc::new(Reenter {
            slot: Arc::downgrade(&slot),
            successor: Waker::from(target.clone()),
            on_drop,
            fail,
        })));
        let result = std::panic::catch_unwind(|| {
            if on_drop {
                slot.register(Waker::noop());
            } else {
                slot.wake();
            }
        });
        if fail {
            let payload = result.unwrap_err();
            assert_eq!(payload.downcast_ref::<&str>(), Some(&"after replacement"));
        } else {
            result.unwrap();
        }
        slot.wake();
        assert_eq!(target.0.load(Ordering::Relaxed), 1);
        assert!(slot.take().is_none());
    }
}

#[test]
fn blocking_batch_recycles_storage_and_retries_full_writers() {
    let (tx, rx) = channel::bounded(2);
    tx.try_send(1).unwrap();
    tx.try_send(2).unwrap();
    let mut third = std::pin::pin!(tx.send(3));
    let mut fourth = std::pin::pin!(tx.send(4));
    assert!(once(third.as_mut()).is_pending());
    assert!(once(fourth.as_mut()).is_pending());
    let mut out = std::collections::VecDeque::with_capacity(16);
    let spare = out.capacity();
    rx.recv_batch_blocking(&mut out).unwrap();
    assert_eq!(out, [1, 2]);
    assert_eq!(once(third.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(once(fourth.as_mut()), Poll::Ready(Ok(())));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rx.recv_batch_blocking(&mut out).unwrap();
    }))
    .is_err());
    assert_eq!(out, [1, 2]);
    out.clear();
    tx.close();
    rx.recv_batch_blocking(&mut out).unwrap();
    assert_eq!(out, [3, 4]);
    assert_eq!(out.capacity(), spare);
    out.clear();
    assert_eq!(rx.recv_batch_blocking(&mut out), Err(channel::RecvError));
    assert!(out.is_empty());
}

#[test]
fn blocking_batch_single_receivers_preserve_final_fifo() {
    let (mut tx, mut rx) = channel::spsc::unbounded();
    let mut out = std::collections::VecDeque::new();
    for i in 0..32 {
        tx.try_send(i).unwrap();
    }
    drop(tx);
    rx.recv_batch_blocking(&mut out).unwrap();
    assert!(out.drain(..).eq(0..32));
    assert_eq!(rx.recv_batch_blocking(&mut out), Err(channel::RecvError));
    let (tx, mut rx) = channel::mpsc::bounded(1);
    tx.try_send(7).unwrap();
    drop(tx);
    rx.recv_batch_blocking(&mut out).unwrap();
    assert_eq!(out.pop_front(), Some(7));
    assert_eq!(rx.recv_batch_blocking(&mut out), Err(channel::RecvError));
}

#[test]
fn guard_restores_mutations_before_failed_notification_and_cancellation() {
    struct Fail;
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            panic!("selected observer");
        }
    }
    for unwind in [false, true] {
        let lock = Mutex::new(Vec::from([1]));
        let mut guard = lock.try_lock().unwrap();
        let mut first = Box::pin(lock.lock());
        let mut second = std::pin::pin!(lock.lock());
        let bad = Waker::from(Arc::new(Fail));
        assert!(first
            .as_mut()
            .poll(&mut Context::from_waker(&bad))
            .is_pending());
        assert!(once(second.as_mut()).is_pending());
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            guard.push(2);
            if unwind {
                panic!("guard owner");
            }
            drop(guard);
        }))
        .unwrap_err();
        let message = if unwind {
            "guard owner"
        } else {
            "selected observer"
        };
        assert_eq!(failure.downcast_ref::<&str>(), Some(&message));
        assert!(lock.try_lock().is_none());
        drop(first);
        assert!(lock.try_lock().is_none());
        let Poll::Ready(mut successor) = once(second.as_mut()) else {
            panic!("cancelled reservation was not forwarded")
        };
        assert_eq!(&*successor, &[1, 2]);
        successor.push(3);
        drop(successor);
        assert_eq!(&*lock.try_lock().unwrap(), &[1, 2, 3]);
    }
}

#[test]
fn writer_cancellation_then_unwind_preserves_gate_and_payload() {
    struct Fail;
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            panic!("reader callback");
        }
    }
    let lock = RwLock::new(String::from("before"));
    let initial = lock.try_read().unwrap();
    let mut abandoned = Box::pin(lock.write());
    let mut queued = std::pin::pin!(lock.read());
    let mut writer = std::pin::pin!(lock.write());
    assert!(once(abandoned.as_mut()).is_pending());
    assert!(once(queued.as_mut()).is_pending());
    assert!(once(writer.as_mut()).is_pending());
    drop(abandoned);
    assert!(lock.try_read().is_none());
    let Poll::Ready(next) = once(queued.as_mut()) else {
        panic!("reader was bypassed")
    };
    assert!(once(writer.as_mut()).is_pending());
    drop(initial);
    assert!(once(writer.as_mut()).is_pending());
    assert_eq!(*next, "before");
    drop(next);
    let Poll::Ready(mut guard) = once(writer.as_mut()) else {
        panic!("writer still waiting")
    };
    let waker = Waker::from(Arc::new(Fail));
    let mut reader = std::pin::pin!(lock.read());
    assert!(reader
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        guard.push_str(" and after");
        panic!("owner");
    }))
    .unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"owner"));
    assert!(lock.try_write().is_none());
    let Poll::Ready(last) = once(reader.as_mut()) else {
        panic!("missing read grant")
    };
    assert_eq!(*last, "before and after");
    drop(last);
    assert_eq!(*lock.try_write().unwrap(), "before and after");
}

#[test]
fn suspended_channel_messages_need_no_unpin_bound_or_duplicate_storage() {
    use std::{marker::PhantomPinned, mem::size_of_val};
    struct Message {
        drops: Arc<AtomicUsize>,
        value: [u8; 1024],
        _pin: PhantomPinned,
    }
    impl Drop for Message {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let make = |byte| Message {
        drops: drops.clone(),
        value: [byte; 1024],
        _pin: PhantomPinned,
    };
    let (tx, rx) = channel::bounded(1);
    assert!(tx.try_send(make(1)).is_ok());
    {
        let cancelled = tx.send(make(2));
        assert!(size_of_val(&cancelled) < 2048);
        let mut cancelled = std::pin::pin!(cancelled);
        assert!(once(cancelled.as_mut()).is_pending());
        assert!(once(cancelled.as_mut()).is_pending());
    }
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    let mut transfer = std::pin::pin!(tx.send(make(3)));
    assert!(once(transfer.as_mut()).is_pending());
    assert_eq!(rx.try_recv().unwrap().value[0], 1);
    assert!(matches!(once(transfer.as_mut()), Poll::Ready(Ok(()))));
    let receive = rx.recv();
    assert!(size_of_val(&receive) < 1024);
    assert_eq!(LocalExecutor::new().run_until(receive).unwrap().value[0], 3);
    assert_eq!(drops.load(Ordering::Relaxed), 3);
}

#[test]
fn budget_exhaustion_leaves_send_payload_outside_fifo() {
    use ritsu::coop::{checkpoint, DEFAULT_BUDGET};
    let (tx, rx) = channel::bounded(1);
    LocalExecutor::new().run_until(async {
        for _ in 0..DEFAULT_BUDGET {
            checkpoint().await;
        }
        let mut send = std::pin::pin!(tx.send(7));
        assert!(once(send.as_mut()).is_pending());
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    });
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
}

#[derive(Debug)]
struct PanicOnRetirement(Arc<AtomicUsize>);
impl Wake for PanicOnRetirement {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}
impl Drop for PanicOnRetirement {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
        panic!("observer retired");
    }
}

fn cancel_while_unwinding<F: Future>(future: F) {
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut pending = std::pin::pin!(future);
        let waker = Waker::from(Arc::new(PanicOnRetirement(observed)));
        assert!(pending
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(waker);
        panic!("outer cancellation");
    }))
    .unwrap_err();
    assert_eq!(
        error.downcast_ref::<&'static str>(),
        Some(&"outer cancellation")
    );
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

fn refresh_while_unwinding<F: Future>(mut listener: Pin<&mut F>) {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    struct Refresh<'a, F: Future>(Pin<&'a mut F>, &'a mut bool);
    impl<F: Future> Drop for Refresh<'_, F> {
        fn drop(&mut self) {
            // Catch a leaked callback panic here so a broken implementation
            // fails the assertion below instead of aborting the test process.
            let result = catch_unwind(AssertUnwindSafe(|| once(self.0.as_mut())));
            *self.1 = matches!(result, Ok(Poll::Pending));
        }
    }

    let count = Arc::new(AtomicUsize::new(0));
    let old = Waker::from(Arc::new(PanicOnRetirement(count.clone())));
    assert!(listener
        .as_mut()
        .poll(&mut Context::from_waker(&old))
        .is_pending());
    drop(old);
    let mut refreshed = false;
    let primary = catch_unwind(AssertUnwindSafe(|| {
        let _refresh = Refresh(listener.as_mut(), &mut refreshed);
        panic!("primary");
    }))
    .unwrap_err();
    assert_eq!(primary.downcast_ref::<&str>(), Some(&"primary"));
    assert!(refreshed);
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn refresh_during_unwind_preserves_primary_panic_and_installs_new_waker() {
    for overflow in [false, true] {
        let queue = WaitQueue::new();
        let peer = overflow.then(|| queue.register());
        let mut listener = queue.register();
        refresh_while_unwinding(Pin::new(&mut listener));
        drop(peer);
        assert!(queue.wake_one());
        assert!(once(Pin::new(&mut listener)).is_ready());
        assert!(queue.is_empty());
    }
}

#[test]
fn pending_signal_refresh_is_guarded_during_unwind() {
    use ritsu::sync::{CancellationToken, Notify, Semaphore};

    let token = CancellationToken::new();
    let mut wait = std::pin::pin!(token.cancelled());
    refresh_while_unwinding(wait.as_mut());
    assert!(token.cancel());
    assert!(once(wait.as_mut()).is_ready());

    let notify = Notify::new();
    let mut notified = notify.notified();
    refresh_while_unwinding(Pin::new(&mut notified));
    notify.notify_one();
    assert!(once(Pin::new(&mut notified)).is_ready());

    let pool = Semaphore::new(1);
    let permit = pool.try_acquire().unwrap();
    let mut acquire = std::pin::pin!(pool.acquire());
    refresh_while_unwinding(acquire.as_mut());
    drop(permit);
    assert!(once(acquire.as_mut()).is_ready());
    assert!(pool.try_acquire().is_some());
}

#[test]
fn unwinding_listener_retirement_keeps_the_first_panic_and_releases_locks() {
    use ritsu::sync::{CancellationToken, Condvar, CountdownLatch, ManualResetEvent, Semaphore};
    let queue = WaitQueue::new();
    cancel_while_unwinding(queue.register());
    assert!(queue.is_empty());
    let manual = ManualResetEvent::new(false);
    cancel_while_unwinding(manual.wait());
    assert!(manual.set());
    let token = CancellationToken::new();
    cancel_while_unwinding(token.cancelled());
    assert!(token.cancel());
    cancel_while_unwinding(Barrier::new(2).wait());
    cancel_while_unwinding(CountdownLatch::new(1).wait());

    let semaphore = Semaphore::new(1);
    let permit = semaphore.try_acquire().unwrap();
    cancel_while_unwinding(semaphore.acquire());
    drop(permit);
    assert!(semaphore.try_acquire().is_some());

    let lock = Mutex::new(0);
    let guard = lock.try_lock().unwrap();
    cancel_while_unwinding(lock.lock());
    let condition = Condvar::new();
    cancel_while_unwinding(condition.wait(guard));
    assert!(!condition.notify_one());
    assert!(lock.try_lock().is_some());
    let rw = RwLock::new(0);
    let read = rw.try_read().unwrap();
    cancel_while_unwinding(rw.write());
    drop(read);
    assert!(rw.try_write().is_some());
}

#[test]
fn unwinding_channel_retirement_keeps_messages_and_cancels_offers() {
    let (tx, rx) = ritsu::channel::oneshot::channel();
    cancel_while_unwinding(rx);
    assert_eq!(tx.send(7), Err(7));

    let (tx, rx) = channel::bounded(1);
    cancel_while_unwinding(rx.recv());
    tx.try_send(1).unwrap();
    cancel_while_unwinding(tx.send(2));
    assert_eq!(rx.try_recv(), Ok(1));
    assert!(rx.is_empty());

    let (tx, rx) = channel::rendezvous::channel();
    cancel_while_unwinding(rx.recv());
    cancel_while_unwinding(tx.send(1));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));

    let (mut reader, mut writer) = channel::pipe::pipe(1);
    cancel_while_unwinding(reader.read_exact(&mut [0]));
    cancel_while_unwinding(writer.write_all(&[1, 2]));
}

#[test]
fn ordinary_and_unwinding_atomic_waker_retirement_have_distinct_panic_behavior() {
    for outer in [true, false] {
        let count = Arc::new(AtomicUsize::new(0));
        let observed = count.clone();
        let error = std::panic::catch_unwind(move || {
            let cell = AtomicWaker::new();
            cell.register(&Waker::from(Arc::new(PanicOnRetirement(observed))));
            if outer {
                panic!("outer cancellation");
            }
            drop(cell);
        })
        .unwrap_err();
        let expected = if outer {
            "outer cancellation"
        } else {
            "observer retired"
        };
        assert_eq!(error.downcast_ref::<&'static str>(), Some(&expected));
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn oneshot_callback_can_finish_the_receiver_before_returning_or_panicking() {
    use ritsu::channel::oneshot::{self, Closed, Receiver};
    use std::sync::Mutex;

    type Completion = Poll<Result<Arc<()>, Closed>>;
    struct Reenter {
        receiver: Mutex<Option<Receiver<Arc<()>>>>,
        result: Mutex<Option<Completion>>,
        cancel: bool,
        fail: bool,
    }
    impl Wake for Reenter {
        fn wake(self: Arc<Self>) {
            let mut receiver = self.receiver.lock().unwrap().take().unwrap();
            if !self.cancel {
                *self.result.lock().unwrap() = Some(once(Pin::new(&mut receiver)));
            }
            drop(receiver);
            if self.fail {
                panic!("callback failed after receiver retirement");
            }
        }
    }

    for cancel in [false, true] {
        for fail in [false, true] {
            for publish in [false, true] {
                let (sender, mut rx) = oneshot::channel();
                let callback = Arc::new(Reenter {
                    receiver: Mutex::new(None),
                    result: Mutex::new(None),
                    cancel,
                    fail,
                });
                assert!(once(Pin::new(&mut rx)).is_pending());
                let wake = Waker::from(callback.clone());
                let mut cx = Context::from_waker(&wake);
                assert!(Pin::new(&mut rx).poll(&mut cx).is_pending());
                drop(wake);
                *callback.receiver.lock().unwrap() = Some(rx);
                let value = Arc::new(());
                if publish {
                    sender.send(value.clone()).unwrap();
                } else {
                    drop(sender);
                }
                assert!(callback.receiver.lock().unwrap().is_none());
                let result = callback.result.lock().unwrap().take();
                match (cancel, publish, result) {
                    (true, _, None) | (false, false, Some(Poll::Ready(Err(Closed)))) => {}
                    (false, true, Some(Poll::Ready(Ok(received)))) => {
                        assert!(Arc::ptr_eq(&received, &value));
                    }
                    _ => panic!("wrong receiver retirement"),
                }
                assert_eq!(Arc::strong_count(&value), 1);
                assert_eq!(Arc::strong_count(&callback), 1);
            }
        }
    }
}

#[test]
fn exclusive_channel_withdrawal_preserves_the_committed_suffix() {
    let (mut tx, mut rx) = channel::spsc::bounded(3);
    let first = Arc::new(1);
    let second = Arc::new(2);
    let third = Arc::new(3);
    let offer = Arc::new(4);
    {
        let mut selected = std::pin::pin!(rx.recv());
        assert!(once(selected.as_mut()).is_pending());
        for value in [&first, &second, &third] {
            tx.try_send(value.clone()).unwrap();
        }
        {
            let mut pending = std::pin::pin!(tx.send(offer.clone()));
            assert!(once(pending.as_mut()).is_pending());
            assert_eq!(Arc::strong_count(&offer), 2);
        }
        assert_eq!(Arc::strong_count(&offer), 1);
        drop(tx);
    }
    assert!(rx.is_closed());
    {
        let mut fresh = std::pin::pin!(rx.recv());
        let Poll::Ready(Ok(value)) = once(fresh.as_mut()) else {
            panic!("selected retry consumed the first payload during withdrawal");
        };
        assert!(Arc::ptr_eq(&value, &first));
    }
    assert_eq!(Arc::strong_count(&first), 1);
    assert_eq!(Arc::strong_count(&second), 2);
    assert_eq!(Arc::strong_count(&third), 2);
    drop(rx);
    assert_eq!(Arc::strong_count(&second), 1);
    assert_eq!(Arc::strong_count(&third), 1);
}

#[test]
fn a_cancelled_writer_passes_no_wake_to_the_next_one_while_a_reader_is_there() {
    struct Probe {
        lock: Arc<RwLock<usize>>,
        calls: AtomicUsize,
    }
    impl Wake for Probe {
        fn wake(self: Arc<Self>) {
            assert!(self.lock.try_read().is_none());
            assert!(self.lock.try_write().is_none());
            self.calls.fetch_add(1, Ordering::Relaxed);
        }
    }

    let lock = Arc::new(RwLock::new(1));
    let observer = || {
        Arc::new(Probe {
            lock: lock.clone(),
            calls: AtomicUsize::new(0),
        })
    };
    let stale = observer();
    let middle = observer();
    let last = observer();
    let initial = lock.try_write().unwrap();
    let mut read = std::pin::pin!(lock.read());
    assert!(once(read.as_mut()).is_pending());
    let mut next = std::pin::pin!(lock.write());
    let reader = {
        let mut head = std::pin::pin!(lock.write());
        assert!(once(head.as_mut()).is_pending());
        for target in [&stale, &middle] {
            let wake = Waker::from(target.clone());
            assert!(next
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
        }
        drop(initial);
        let Poll::Ready(reader) = once(read.as_mut()) else {
            panic!("the reader did not get its share");
        };
        assert_eq!(*reader, 1);
        reader
    };
    assert_eq!(stale.calls.load(Ordering::Relaxed), 0);
    assert_eq!(middle.calls.load(Ordering::Relaxed), 0);
    let wake = Waker::from(last.clone());
    assert!(next
        .as_mut()
        .poll(&mut Context::from_waker(&wake))
        .is_pending());
    assert_eq!(last.calls.load(Ordering::Relaxed), 0);
    drop(reader);
    assert_eq!(last.calls.load(Ordering::Relaxed), 1);
    let Poll::Ready(mut writer) = next.as_mut().poll(&mut Context::from_waker(&wake)) else {
        panic!("selected writer failed to acquire after the last reader");
    };
    *writer = 7;
    drop(writer);
    assert_eq!(*lock.try_read().unwrap(), 7);
}

#[test]
fn last_reader_callback_can_cancel_a_drain_and_run_its_successor() {
    type Writer = Pin<Box<dyn Future<Output = ()> + Send>>;
    struct Reenter {
        waiting: std::sync::Mutex<Option<(Writer, Writer)>>,
        calls: AtomicUsize,
    }
    impl Wake for Reenter {
        fn wake(self: Arc<Self>) {
            let (abandon, mut successor) = self.waiting.lock().unwrap().take().unwrap();
            drop(abandon);
            assert!(once(successor.as_mut()).is_ready());
            self.calls.fetch_add(1, Ordering::Relaxed);
        }
    }

    let lock = Arc::new(RwLock::new(1));
    let reader = lock.try_read().unwrap();
    let callback = Arc::new(Reenter {
        waiting: std::sync::Mutex::new(None),
        calls: AtomicUsize::new(0),
    });
    let make_writer = |value| -> Writer {
        let lock = lock.clone();
        Box::pin(async move { *lock.write().await = value })
    };
    let mut first = make_writer(2);
    let wake = Waker::from(callback.clone());
    assert!(first
        .as_mut()
        .poll(&mut Context::from_waker(&wake))
        .is_pending());
    let mut next = make_writer(3);
    assert!(once(next.as_mut()).is_pending());
    *callback.waiting.lock().unwrap() = Some((first, next));
    drop(wake);
    drop(reader);
    assert_eq!(callback.calls.load(Ordering::Relaxed), 1);
    assert_eq!(Arc::strong_count(&callback), 1);
    assert_eq!(*lock.try_write().unwrap(), 3);
}

#[test]
fn exclusive_lock_access_recovers_the_unique_payload_after_guards() {
    let original = Arc::new(0);
    let update = Arc::new(1);
    let mut lock = Mutex::new(original.clone());
    {
        let mut guard = lock.try_lock().unwrap();
        assert!(Arc::ptr_eq(&guard, &original));
        *guard = update.clone();
    }
    assert!(Arc::ptr_eq(lock.get_mut(), &update));
    *lock.get_mut() = original.clone();
    let mut shared = RwLock::new(lock.into_inner());
    {
        let first = shared.try_read().unwrap();
        let second = shared.try_read().unwrap();
        assert!(Arc::ptr_eq(&first, &original));
        assert!(Arc::ptr_eq(&first, &second));
    }
    *shared.try_write().unwrap() = update.clone();
    assert!(Arc::ptr_eq(shared.get_mut(), &update));
    *shared.get_mut() = original.clone();
    assert!(Arc::ptr_eq(&shared.into_inner(), &original));
    assert_eq!(Arc::strong_count(&original), 1);
    assert_eq!(Arc::strong_count(&update), 1);
}

#[test]
fn observer_retirement_can_select_then_unwind_the_refreshing_mutex_waiter() {
    type Waiting = Pin<Box<dyn Future<Output = ()> + Send>>;
    struct CancelOnRetirement(std::sync::Mutex<Option<Waiting>>);
    impl Wake for CancelOnRetirement {
        fn wake(self: Arc<Self>) {
            panic!("unexpected wake of a retired observer");
        }
    }
    impl Drop for CancelOnRetirement {
        fn drop(&mut self) {
            drop(self.0.get_mut().unwrap().take());
            panic!("retired after forwarding");
        }
    }
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let lock = Arc::new(Mutex::new(42));
    let held = lock.try_lock().unwrap();
    let mut head: Waiting = {
        let own = lock.clone();
        Box::pin(async move { drop(own.lock().await) })
    };
    assert!(once(head.as_mut()).is_pending());
    let fresh = Arc::new(Count(AtomicUsize::new(0)));
    let tail = Arc::new(Count(AtomicUsize::new(0)));
    let mut last = std::pin::pin!(lock.lock());
    {
        let mut refreshing = std::pin::pin!(lock.lock());
        let stale = Waker::from(Arc::new(CancelOnRetirement(std::sync::Mutex::new(Some(
            head,
        )))));
        assert!(refreshing
            .as_mut()
            .poll(&mut Context::from_waker(&stale))
            .is_pending());
        drop(stale);
        let tail_wake = Waker::from(tail.clone());
        assert!(last
            .as_mut()
            .poll(&mut Context::from_waker(&tail_wake))
            .is_pending());
        drop(held);
        let next = Waker::from(fresh.clone());
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(refreshing.as_mut().poll(&mut Context::from_waker(&next)));
        }))
        .unwrap_err();
        assert_eq!(
            failure.downcast_ref::<&str>(),
            Some(&"retired after forwarding")
        );
        assert_eq!(fresh.0.load(Ordering::Relaxed), 1);
        assert_eq!(tail.0.load(Ordering::Relaxed), 0);
        assert!(lock.try_lock().is_none());
    }
    assert_eq!(tail.0.load(Ordering::Relaxed), 1);
    let Poll::Ready(guard) = once(last.as_mut()) else {
        panic!("reservation was lost during cancellation")
    };
    assert_eq!(*guard, 42);
}

#[test]
fn queued_reader_prefix_cannot_pass_its_writer_boundary() {
    // Every subset of the selected readers can cancel. The later reader
    // must observe the write even when all of its predecessors cancel.
    for cancel in 0..8 {
        let lock = RwLock::new(41usize);
        let initial = lock.try_write().unwrap();
        let prefix: Vec<_> = (0..3)
            .map(|_| {
                let mut reader = Box::pin(lock.read());
                assert!(once(reader.as_mut()).is_pending());
                reader
            })
            .collect();
        let mut writer = std::pin::pin!(lock.write());
        assert!(once(writer.as_mut()).is_pending());
        let mut later = std::pin::pin!(lock.read());
        assert!(once(later.as_mut()).is_pending());
        drop(initial);
        let mut guards = Vec::new();
        for (index, mut reader) in prefix.into_iter().enumerate() {
            assert!(once(later.as_mut()).is_pending());
            assert!(once(writer.as_mut()).is_pending());
            assert!(lock.try_read().is_none());
            if cancel & (1 << index) == 0 {
                let Poll::Ready(guard) = once(reader.as_mut()) else {
                    panic!("the next selected reader must receive its snapshot")
                };
                assert_eq!(*guard, 41);
                guards.push(guard);
            }
        }
        while !guards.is_empty() {
            assert!(once(writer.as_mut()).is_pending());
            assert!(once(later.as_mut()).is_pending());
            guards.pop();
        }
        let Poll::Ready(mut guard) = once(writer.as_mut()) else {
            panic!("writer was stranded after the reader prefix retired")
        };
        *guard += 1;
        assert!(once(later.as_mut()).is_pending());
        drop(guard);
        let Poll::Ready(value) = once(later.as_mut()) else {
            panic!("writer failed to release the later reader")
        };
        assert_eq!(*value, 42);
    }
}

fn during_delayed_wake<F: Future>(
    waiter: F,
    select: impl FnOnce() + Send,
    during: impl FnOnce(Pin<Box<F>>),
) {
    use std::{sync::mpsc, time::Duration};

    const TIMEOUT: Duration = Duration::from_secs(20);
    struct Delayed {
        entered: mpsc::Sender<()>,
        resume: std::sync::Mutex<mpsc::Receiver<()>>,
    }
    impl Wake for Delayed {
        fn wake(self: Arc<Self>) {
            self.entered.send(()).unwrap();
            self.resume.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    }
    let (entered, signal) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let fresh = Waker::from(Arc::new(Delayed {
        entered,
        resume: std::sync::Mutex::new(resume),
    }));
    let mut waiter = Box::pin(waiter);
    assert!(once(waiter.as_mut()).is_pending());
    assert!(waiter
        .as_mut()
        .poll(&mut Context::from_waker(&fresh))
        .is_pending());
    std::thread::scope(|scope| {
        scope.spawn(select);
        signal.recv_timeout(TIMEOUT).unwrap();
        during(waiter);
        release.send(()).unwrap();
    });
}

fn with_delayed_wake<F: Future>(
    waiter: F,
    select: impl FnOnce() + Send,
    acquired: impl FnOnce(F::Output),
) {
    during_delayed_wake(waiter, select, |mut waiter| {
        let Poll::Ready(outcome) = once(waiter.as_mut()) else {
            panic!("selected ticket was lost")
        };
        acquired(outcome);
    });
}

#[test]
fn selected_mutex_drop_hands_off_while_its_own_callback_runs() {
    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let lock = Mutex::new(7);
    let initial = lock.try_lock().unwrap();
    let count = Arc::new(Count::default());
    let waker = Waker::from(count.clone());
    during_delayed_wake(
        lock.lock(),
        move || drop(initial),
        |selected| {
            let mut follower = std::pin::pin!(lock.lock());
            let mut cx = Context::from_waker(&waker);
            assert!(follower.as_mut().poll(&mut cx).is_pending());
            drop(selected);
            assert_eq!(count.0.load(Ordering::Relaxed), 1);
            assert!(lock.try_lock().is_none());
            let Poll::Ready(mut guard) = follower.as_mut().poll(&mut cx) else {
                panic!("reservation did not transfer");
            };
            *guard += 1;
        },
    );
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(*lock.try_lock().unwrap(), 8);
}

#[test]
fn selected_permit_drop_returns_one_credit_during_its_callback() {
    for waiting in [false, true] {
        let pool = ritsu::sync::Semaphore::new(1);
        let initial = pool.try_acquire().unwrap();
        during_delayed_wake(
            pool.acquire(),
            move || drop(initial),
            |selected| {
                let mut next = std::pin::pin!(pool.acquire());
                if waiting {
                    assert!(once(next.as_mut()).is_pending());
                }
                assert_eq!(pool.available_permits(), 0);
                drop(selected);
                assert_eq!(pool.available_permits(), usize::from(!waiting));
                let Poll::Ready(held) = once(next.as_mut()) else {
                    panic!("selected credit was not recovered");
                };
                assert!(pool.try_acquire().is_none());
                drop(held);
                assert_eq!(pool.available_permits(), 1);
            },
        );
        assert_eq!(pool.available_permits(), 1);
    }
}

#[test]
fn selected_signal_drop_merges_with_a_new_publication_during_its_callback() {
    let signal = ritsu::sync::Notify::new();
    during_delayed_wake(
        signal.notified(),
        || signal.notify_one(),
        |selected| {
            signal.notify_one();
            drop(selected);
            assert!(once(std::pin::pin!(signal.notified())).is_ready());
            assert!(once(std::pin::pin!(signal.notified())).is_pending());
        },
    );
    assert!(once(std::pin::pin!(signal.notified())).is_pending());
}

#[test]
fn mutex_repoll_can_claim_while_refreshed_callback_runs() {
    let lock = Mutex::new(7);
    let initial = lock.try_lock().unwrap();
    with_delayed_wake(lock.lock(), move || drop(initial), |mut guard| *guard += 1);
    assert_eq!(*lock.try_lock().unwrap(), 8);
}

#[test]
fn permit_repoll_can_claim_while_refreshed_callback_runs() {
    let pool = ritsu::sync::Semaphore::new(1);
    let initial = pool.try_acquire().unwrap();
    with_delayed_wake(
        pool.acquire(),
        move || drop(initial),
        |guard| {
            assert_eq!(pool.available_permits(), 0);
            drop(guard);
            assert_eq!(pool.available_permits(), 1);
        },
    );
    assert_eq!(pool.available_permits(), 1);
}

#[test]
fn signal_repoll_can_claim_while_refreshed_callback_runs() {
    let signal = ritsu::sync::Notify::new();
    with_delayed_wake(
        signal.notified(),
        || signal.notify_one(),
        |()| {
            signal.notify_one();
            signal.notify_one();
        },
    );
    assert!(once(std::pin::pin!(signal.notified())).is_ready());
    assert!(once(std::pin::pin!(signal.notified())).is_pending());
}

#[test]
fn cancelling_inside_a_notify_callback_targets_the_new_observer() {
    use ritsu::sync::{Notified, Notify};
    use std::sync::Mutex as Cell;

    struct Counter(AtomicUsize);
    impl Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    struct Forward {
        first: Cell<Option<Notified>>,
        second: Cell<Notified>,
        fresh: Waker,
    }
    impl Wake for Forward {
        fn wake(self: Arc<Self>) {
            let mut second = self.second.lock().unwrap();
            assert!(Pin::new(&mut *second)
                .poll(&mut Context::from_waker(&self.fresh))
                .is_pending());
            drop(second);
            let abandoned = self.first.lock().unwrap().take().unwrap();
            drop(abandoned);
        }
    }
    let notify = Notify::new();
    let stale = Arc::new(Counter(AtomicUsize::new(0)));
    let fresh = Arc::new(Counter(AtomicUsize::new(0)));
    let dispatch = Arc::new(Forward {
        first: Cell::new(Some(notify.notified())),
        second: Cell::new(notify.notified()),
        fresh: Waker::from(fresh.clone()),
    });
    let head = Waker::from(dispatch.clone());
    assert!(Pin::new(dispatch.first.lock().unwrap().as_mut().unwrap())
        .poll(&mut Context::from_waker(&head))
        .is_pending());
    assert!(Pin::new(&mut *dispatch.second.lock().unwrap())
        .poll(&mut Context::from_waker(&Waker::from(stale.clone())))
        .is_pending());
    notify.notify_one();
    assert_eq!(stale.0.load(Ordering::Relaxed), 0);
    assert_eq!(fresh.0.load(Ordering::Relaxed), 1);
    assert!(once(Pin::new(&mut *dispatch.second.lock().unwrap())).is_ready());
    assert!(once(std::pin::pin!(notify.notified())).is_pending());
}

#[test]
fn blocking_batch_preserves_an_overdue_ticket_and_passes_the_writer_turn() {
    let (tx, rx) = channel::bounded(2);
    let mut waiting = std::pin::pin!(rx.recv());
    assert!(once(waiting.as_mut()).is_pending());
    tx.try_send(0).unwrap();
    assert_eq!(rx.try_recv(), Ok(0));
    assert!(once(waiting.as_mut()).is_pending());

    // One item is reserved. The second enables a whole-queue swap.
    tx.try_send(1).unwrap();
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    tx.try_send(2).unwrap();
    let mut sender = std::pin::pin!(tx.send(3));
    assert!(once(sender.as_mut()).is_pending());
    let mut batch = std::collections::VecDeque::new();
    rx.recv_batch_blocking(&mut batch).unwrap();
    assert_eq!(batch, [1, 2]);

    // The reader lost the whole batch but keeps the next item.
    assert!(once(waiting.as_mut()).is_pending());
    assert_eq!(once(sender.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(once(waiting.as_mut()), Poll::Ready(Ok(3)));
}

#[test]
fn repeated_batches_preserve_two_reservations_until_head_withdrawal() {
    let (tx, rx) = channel::bounded(3);
    let mut first = Box::pin(rx.recv());
    let mut second = std::pin::pin!(rx.recv());
    assert!(once(first.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());

    // Both selected readers lose the first retry and become overdue.
    tx.try_send(0).unwrap();
    tx.try_send(1).unwrap();
    assert_eq!(rx.try_recv(), Ok(0));
    assert_eq!(rx.try_recv(), Ok(1));
    assert!(once(second.as_mut()).is_pending());
    assert!(once(first.as_mut()).is_pending());

    let mut batch = std::collections::VecDeque::new();
    for n in 1..=8 {
        let base = 3 * n;
        tx.try_send(base).unwrap();
        tx.try_send(base + 1).unwrap();
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        tx.try_send(base + 2).unwrap();
        rx.recv_batch_blocking(&mut batch).unwrap();
        assert_eq!(batch, [base, base + 1, base + 2]);
        batch.clear();
        assert!(once(second.as_mut()).is_pending());
        assert!(once(first.as_mut()).is_pending());
    }

    tx.try_send(99).unwrap();
    assert!(once(second.as_mut()).is_pending());
    drop(first);
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(99)));
}

#[test]
fn revoked_offers_preserve_the_first_rendezvous_reader_position() {
    let (tx, rx) = channel::rendezvous::channel();
    let mut first = std::pin::pin!(rx.recv());
    let mut second = std::pin::pin!(rx.recv());
    assert!(once(first.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    for value in 0..8 {
        let mut sender = Box::pin(tx.send(value));
        assert!(once(sender.as_mut()).is_pending());
        drop(sender);
        assert!(once(first.as_mut()).is_pending());
        assert!(once(second.as_mut()).is_pending());
    }

    let mut sender = std::pin::pin!(tx.send(42));
    assert!(once(sender.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(42)));
    assert_eq!(once(sender.as_mut()), Poll::Ready(Ok(())));
}

#[test]
fn selected_offer_reclaims_only_unmatched_payloads() {
    struct Value<'a>(usize, &'a [AtomicUsize; 3]);
    impl Drop for Value<'_> {
        fn drop(&mut self) {
            self.1[self.0].fetch_add(1, Ordering::Relaxed);
        }
    }

    let drops = [const { AtomicUsize::new(0) }; 3];
    let (tx, rx) = channel::rendezvous::channel();
    let mut reader = std::pin::pin!(rx.recv());
    assert!(once(reader.as_mut()).is_pending());
    let mut first = Box::pin(tx.send(Value(0, &drops)));
    let mut second = Box::pin(tx.send(Value(1, &drops)));
    let mut third = Box::pin(tx.send(Value(2, &drops)));
    assert!(once(first.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    assert!(once(third.as_mut()).is_pending());

    drop(first);
    assert_eq!(drops[0].load(Ordering::Relaxed), 1);
    let Poll::Ready(Ok(value)) = once(reader.as_mut()) else {
        panic!("selected receiver did not take the oldest surviving offer");
    };
    assert_eq!(value.0, 1);
    drop(second);
    drop(third);
    assert_eq!(drops[1].load(Ordering::Relaxed), 0);
    assert_eq!(drops[2].load(Ordering::Relaxed), 1);
    drop(value);
    assert!(drops.iter().all(|count| count.load(Ordering::Relaxed) == 1));
}

#[test]
fn closed_rendezvous_distinguishes_matches_from_unclaimed_offers_in_any_order() {
    use channel::SendError;

    for reverse in [false, true] {
        let (tx, rx) = channel::rendezvous::channel();
        let mut matched = std::pin::pin!(tx.send(1));
        let mut left = std::pin::pin!(tx.send(2));
        let mut right = std::pin::pin!(tx.send(3));
        assert!(once(matched.as_mut()).is_pending());
        assert!(once(left.as_mut()).is_pending());
        assert!(once(right.as_mut()).is_pending());
        assert_eq!(rx.try_recv(), Ok(1));
        assert!(rx.close());
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
        if reverse {
            assert_eq!(once(right.as_mut()), Poll::Ready(Err(SendError(3))));
        }
        assert_eq!(once(matched.as_mut()), Poll::Ready(Ok(())));
        assert_eq!(once(left.as_mut()), Poll::Ready(Err(SendError(2))));
        if !reverse {
            assert_eq!(once(right.as_mut()), Poll::Ready(Err(SendError(3))));
        }
    }
}

#[test]
fn closing_rendezvous_returns_an_offer_while_its_wake_is_detached() {
    let (tx, rx) = channel::rendezvous::channel();
    with_delayed_wake(
        tx.send(String::from("unmatched")),
        || {
            assert!(rx.close());
        },
        |outcome| {
            assert_eq!(outcome.unwrap_err().0, "unmatched");
            assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
        },
    );
}

#[test]
fn matched_rendezvous_reports_success_while_the_reader_wakes_it() {
    let (tx, rx) = channel::rendezvous::channel();
    during_delayed_wake(
        tx.send(String::from("matched")),
        || {
            assert_eq!(rx.try_recv().unwrap(), "matched");
        },
        |mut waiter| {
            assert!(tx.close());
            assert_eq!(once(waiter.as_mut()), Poll::Ready(Ok(())));
        },
    );
}

#[test]
fn rendezvous_close_visits_both_sides_of_a_reused_numeric_ticket() {
    use channel::RecvError;

    struct Fail(AtomicUsize);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            let visit = self.0.fetch_add(1, Ordering::Relaxed);
            std::panic::panic_any(visit);
        }
    }

    let (tx, rx) = channel::rendezvous::channel();
    let mut initial = std::pin::pin!(tx.send(1));
    assert!(once(initial.as_mut()).is_pending());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(once(initial.as_mut()), Poll::Ready(Ok(())));

    // The next writer selects the first reader, leaving the second
    // reader and second writer registered with equal ticket numbers.
    let mut selected = std::pin::pin!(rx.recv());
    let mut waiting = std::pin::pin!(rx.recv());
    let mut writer = std::pin::pin!(tx.send(2));
    let failures = Arc::new(Fail(AtomicUsize::new(0)));
    let waker = Waker::from(failures.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(once(selected.as_mut()).is_pending());
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    assert!(writer.as_mut().poll(&mut cx).is_pending());
    let failure = std::panic::catch_unwind(|| tx.close()).unwrap_err();
    assert_eq!(failure.downcast_ref::<usize>(), Some(&0));
    assert_eq!(failures.0.load(Ordering::Relaxed), 2);
    assert_eq!(once(selected.as_mut()), Poll::Ready(Err(RecvError)));
    assert_eq!(once(waiting.as_mut()), Poll::Ready(Err(RecvError)));
    let result = once(writer.as_mut());
    assert_eq!(result, Poll::Ready(Err(channel::SendError(2))));
}

#[test]
fn last_consumer_finishes_guarded_wakes_before_the_first_fifo_panic_escapes() {
    type Log = Arc<std::sync::Mutex<Vec<u8>>>;

    struct Fail(Log);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            self.0.lock().unwrap().push(0);
            std::panic::panic_any(0u8);
        }
    }

    struct Item(u8, Log);
    impl Drop for Item {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
            if self.0 < 3 {
                std::panic::panic_any(self.0);
            }
        }
    }

    let log = Log::default();
    let (tx, rx) = channel::bounded(3);
    for i in 1..=3 {
        assert!(tx.try_send(Item(i, log.clone())).is_ok());
    }
    let mut waiting = std::pin::pin!(tx.send(Item(4, log.clone())));
    let wake = Waker::from(Arc::new(Fail(log.clone())));
    let mut cx = Context::from_waker(&wake);
    assert!(waiting.as_mut().poll(&mut cx).is_pending());

    let failure = std::panic::catch_unwind(|| drop(rx)).unwrap_err();
    assert_eq!(failure.downcast_ref::<u8>(), Some(&1));
    assert_eq!(*log.lock().unwrap(), [0, 1, 2, 3]);
    let Poll::Ready(Err(channel::SendError(rejected))) = once(waiting.as_mut()) else {
        panic!("missing rejected send");
    };
    assert_eq!(rejected.0, 4);
    drop(rejected);
    assert_eq!(*log.lock().unwrap(), [0, 1, 2, 3, 4]);
}

#[test]
fn selected_rendezvous_keeps_payload_and_writer_identity_after_wake_failure() {
    struct Fail(AtomicUsize);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic!("committed writer");
        }
    }

    let (tx, rx) = channel::rendezvous::channel();
    let mut reader = std::pin::pin!(rx.recv());
    assert!(once(reader.as_mut()).is_pending());
    let first = Arc::new(42);
    let other = Arc::new(42);
    let mut a = std::pin::pin!(tx.send(first.clone()));
    let mut b = std::pin::pin!(tx.send(other.clone()));
    let calls = Arc::new(Fail(AtomicUsize::new(0)));
    let waker = Waker::from(calls.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(a.as_mut().poll(&mut cx).is_pending());
    assert!(once(b.as_mut()).is_pending());
    let Poll::Ready(Ok(value)) = once(reader.as_mut()) else {
        panic!("lost matched offer");
    };
    assert!(Arc::ptr_eq(&value, &first));
    assert_eq!(calls.0.load(Ordering::Relaxed), 1);
    assert_eq!(once(a.as_mut()), Poll::Ready(Ok(())));
    assert!(tx.close());
    let Poll::Ready(Err(channel::SendError(value))) = once(b.as_mut()) else {
        panic!("lost unmatched offer");
    };
    assert!(Arc::ptr_eq(&value, &other));
    assert_eq!(calls.0.load(Ordering::Relaxed), 1);
}

#[test]
fn cancelling_an_offer_keeps_the_observer_failure_and_drops_the_value_once() {
    struct Item(Arc<AtomicUsize>);
    impl Drop for Item {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic!("value retired");
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = channel::rendezvous::channel();
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut send = std::pin::pin!(tx.send(Item(drops.clone())));
        let waker = Waker::from(Arc::new(PanicOnRetirement(calls.clone())));
        let mut cx = Context::from_waker(&waker);
        assert!(send.as_mut().poll(&mut cx).is_pending());
    }))
    .unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"observer retired"));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn first_exchange_survives_both_callback_failures_in_order() {
    type Log = Arc<std::sync::Mutex<Vec<usize>>>;

    struct Fail(usize, Log);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            self.1.lock().unwrap().push(self.0);
            panic!("callback failed");
        }
    }

    let log = Log::default();
    let reader = Waker::from(Arc::new(Fail(1, log.clone())));
    let writer = Waker::from(Arc::new(Fail(2, log.clone())));
    let mut read_cx = Context::from_waker(&reader);
    let mut write_cx = Context::from_waker(&writer);
    let (tx, rx) = channel::rendezvous::channel();
    let mut recv = std::pin::pin!(rx.recv());
    let mut send = std::pin::pin!(tx.send(42));
    assert!(recv.as_mut().poll(&mut read_cx).is_pending());
    assert!(send.as_mut().poll(&mut write_cx).is_pending());
    assert_eq!(*log.lock().unwrap(), [1]);
    assert_eq!(once(recv.as_mut()), Poll::Ready(Ok(42)));
    assert_eq!(*log.lock().unwrap(), [1, 2]);
    assert_eq!(once(send.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*log.lock().unwrap(), [1, 2]);
}

#[test]
fn a_reentrant_retirement_accepts_the_offer_and_wakes_its_replacement() {
    struct Retire(channel::rendezvous::Receiver<usize>, Arc<AtomicUsize>);
    impl Wake for Retire {
        fn wake(self: Arc<Self>) {
            self.1.store(usize::MAX, Ordering::Relaxed);
        }
    }
    impl Drop for Retire {
        fn drop(&mut self) {
            if self.1.load(Ordering::Relaxed) == usize::MAX {
                return;
            }
            self.1.store(self.0.try_recv().unwrap(), Ordering::Relaxed);
            panic!("accepted during retirement");
        }
    }
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (tx, rx) = channel::rendezvous::channel();
    let accepted = Arc::new(AtomicUsize::new(0));
    let fresh = Arc::new(Count(AtomicUsize::new(0)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut send = std::pin::pin!(tx.send(17));
        {
            let old = Waker::from(Arc::new(Retire(rx.clone(), accepted.clone())));
            let mut cx = Context::from_waker(&old);
            assert!(send.as_mut().poll(&mut cx).is_pending());
        }
        let replacement = Waker::from(fresh.clone());
        let mut cx = Context::from_waker(&replacement);
        assert!(send.as_mut().poll(&mut cx).is_pending());
    }))
    .unwrap_err();
    let message = failure.downcast_ref::<&str>();
    assert_eq!(message, Some(&"accepted during retirement"));
    assert_eq!(accepted.load(Ordering::Relaxed), 17);
    assert_eq!(fresh.0.load(Ordering::Relaxed), 1);
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn a_panicking_writer_cannot_suppress_the_reader_of_a_committed_send() {
    struct Observe(Arc<std::sync::Mutex<Vec<u8>>>, u8);
    impl Wake for Observe {
        fn wake(self: Arc<Self>) {
            self.0.lock().unwrap().push(self.1);
            if self.1 == 1 {
                panic!("selected writer failed");
            }
        }
    }

    let visits = Arc::new(std::sync::Mutex::new(Vec::new()));
    let writer = Waker::from(Arc::new(Observe(visits.clone(), 1)));
    let reader = Waker::from(Arc::new(Observe(visits.clone(), 2)));
    let (tx, rx) = channel::bounded(2);
    tx.try_send(1).unwrap();
    tx.try_send(2).unwrap();
    let mut first = std::pin::pin!(tx.send(3));
    let mut second = std::pin::pin!(tx.send(4));
    assert!(once(first.as_mut()).is_pending());
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(&writer))
        .is_pending());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(rx.try_recv(), Ok(2));
    let mut pending = std::pin::pin!(rx.recv());
    assert!(pending
        .as_mut()
        .poll(&mut Context::from_waker(&reader))
        .is_pending());
    assert!(visits.lock().unwrap().is_empty());
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*visits.lock().unwrap(), [1, 2]);
    assert_eq!(once(pending.as_mut()), Poll::Ready(Ok(3)));
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(4));
    assert_eq!(*visits.lock().unwrap(), [1, 2]);
}

#[test]
fn writer_callback_can_transfer_the_selected_read_before_its_wake() {
    type Pending = Pin<Box<dyn Future<Output = ()> + Send>>;
    type Log = Arc<std::sync::Mutex<Vec<u8>>>;
    struct Cancel(Log, std::sync::Mutex<Option<Pending>>);
    impl Wake for Cancel {
        fn wake(self: Arc<Self>) {
            self.0.lock().unwrap().push(1);
            let victim = self.1.lock().unwrap().take();
            drop(victim);
        }
    }
    struct Mark(Log, u8);
    impl Wake for Mark {
        fn wake(self: Arc<Self>) {
            self.0.lock().unwrap().push(self.1);
        }
    }

    let visits = Log::default();
    let cancel = Arc::new(Cancel(visits.clone(), std::sync::Mutex::new(None)));
    let writer = Waker::from(cancel.clone());
    let stale = Waker::from(Arc::new(Mark(visits.clone(), 2)));
    let fresh = Waker::from(Arc::new(Mark(visits.clone(), 3)));
    let (tx, rx) = channel::bounded(2);
    tx.try_send(1).unwrap();
    tx.try_send(2).unwrap();
    let mut first = std::pin::pin!(tx.send(3));
    let mut second = std::pin::pin!(tx.send(4));
    assert!(once(first.as_mut()).is_pending());
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(&writer))
        .is_pending());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(rx.try_recv(), Ok(2));
    let old = rx.clone();
    let mut previous: Pending = Box::pin(async move {
        let _ = old.recv().await;
    });
    assert!(previous
        .as_mut()
        .poll(&mut Context::from_waker(&stale))
        .is_pending());
    *cancel.1.lock().unwrap() = Some(previous);
    let mut next = std::pin::pin!(rx.recv());
    assert!(next
        .as_mut()
        .poll(&mut Context::from_waker(&fresh))
        .is_pending());
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*visits.lock().unwrap(), [1, 3, 2]);
    assert_eq!(once(next.as_mut()), Poll::Ready(Ok(3)));
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(4));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn writer_turn_starts_only_on_full_and_stops_on_refill() {
    struct Mark(usize, Arc<std::sync::Mutex<Vec<usize>>>);
    impl Wake for Mark {
        fn wake(self: Arc<Self>) {
            self.1.lock().unwrap().push(self.0);
        }
    }
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (tx, rx) = channel::bounded(3);
    for n in 0..3 {
        tx.try_send(n).unwrap();
    }
    let mut writes = [3, 4, 5, 6, 7].map(|n| Box::pin(tx.send(n)));
    for (id, write) in writes.iter_mut().enumerate() {
        let wake = Waker::from(Arc::new(Mark(id, log.clone())));
        assert!(write
            .as_mut()
            .poll(&mut Context::from_waker(&wake))
            .is_pending());
    }
    let [mut first, mut second, cancelled, mut fourth, mut fifth] = writes;
    assert_eq!(rx.try_recv(), Ok(0));
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(*log.lock().unwrap(), [0]);
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*log.lock().unwrap(), [0, 1]);
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*log.lock().unwrap(), [0, 1]);
    let mut batch = std::collections::VecDeque::new();
    rx.recv_batch_blocking(&mut batch).unwrap();
    assert_eq!(batch, [2, 3, 4]);
    assert_eq!(*log.lock().unwrap(), [0, 1, 2]);
    drop(cancelled);
    assert_eq!(*log.lock().unwrap(), [0, 1, 2, 3]);
    assert_eq!(once(fourth.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*log.lock().unwrap(), [0, 1, 2, 3, 4]);
    assert_eq!(once(fifth.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(6));
    assert_eq!(rx.try_recv(), Ok(7));
    assert_eq!(*log.lock().unwrap(), [0, 1, 2, 3, 4]);
}

#[test]
fn close_keeps_the_detached_observer_of_a_cancelled_sender() {
    type Pending = Pin<Box<dyn Future<Output = ()> + Send>>;
    struct Cancel(std::sync::Mutex<Option<Pending>>);
    impl Wake for Cancel {
        fn wake(self: Arc<Self>) {
            let victim = self.0.lock().unwrap().take();
            drop(victim);
        }
    }
    struct Visit(std::sync::Weak<usize>, AtomicUsize);
    impl Wake for Visit {
        fn wake(self: Arc<Self>) {
            assert!(self.0.upgrade().is_none());
            self.1.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (tx, rx) = channel::bounded(1);
    tx.try_send(Arc::new(7)).unwrap();
    let cancel = Arc::new(Cancel(std::sync::Mutex::new(None)));
    let wake = Waker::from(cancel.clone());
    let mut first = std::pin::pin!(tx.send(Arc::new(8)));
    assert!(first
        .as_mut()
        .poll(&mut Context::from_waker(&wake))
        .is_pending());

    let private = Arc::new(9);
    let seen = Arc::new(Visit(Arc::downgrade(&private), AtomicUsize::new(0)));
    let stale = Waker::from(seen.clone());
    let other = tx.clone();
    let mut second: Pending = Box::pin(async move {
        let _ = other.send(private).await;
    });
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(&stale))
        .is_pending());
    *cancel.0.lock().unwrap() = Some(second);
    assert!(tx.close());
    assert_eq!(seen.1.load(Ordering::Relaxed), 1);
    let Poll::Ready(Err(channel::SendError(value))) = once(first.as_mut()) else {
        panic!("live sender lost its input on close");
    };
    assert_eq!(*value, 8);
    assert_eq!(rx.try_recv(), Ok(Arc::new(7)));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    assert!(!tx.close());
    assert_eq!(seen.1.load(Ordering::Relaxed), 1);
}

// Counts synchronous deliveries to one fixture waker, not scheduler activations.
macro_rules! assert_wakes {
    ($scope:literal, $counter:expr, $limit:literal, $body:block) => {{
        let counter = &$counter;
        let before = counter.load(Ordering::Relaxed);
        let result = $body;
        let wakes = counter.load(Ordering::Relaxed) - before;
        let limit = $limit;
        assert!(
            wakes <= limit,
            "{}: over: {wakes} observer wakes (limit {limit})",
            $scope
        );
        result
    }};
}

#[test]
fn exhausted_sender_withdraws_without_waking_an_overtaken_peer() {
    use ritsu::coop::{checkpoint, DEFAULT_BUDGET};

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (tx, rx) = channel::bounded(1);
    tx.try_send(Arc::new(0)).unwrap();
    let payload = Arc::new(3);
    let mut first = std::pin::pin!(tx.send(Arc::new(1)));
    let mut second = std::pin::pin!(tx.send(Arc::new(2)));
    let mut third = Box::pin(tx.send(payload.clone()));
    let mut last = std::pin::pin!(tx.send(Arc::new(4)));
    let older = Arc::new(Count(AtomicUsize::new(0)));
    let fresh = Arc::new(Count(AtomicUsize::new(0)));
    let tail = Arc::new(Count(AtomicUsize::new(0)));
    let registered = Waker::from(fresh.clone());
    let later = Waker::from(tail.clone());
    assert!(once(first.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    assert!(once(third.as_mut()).is_pending());
    let mut cx = Context::from_waker(&later);
    assert!(last.as_mut().poll(&mut cx).is_pending());

    // Select three senders, then steal the slot from each of them.
    for _ in 0..3 {
        rx.try_recv().unwrap();
        tx.try_send(Arc::new(0)).unwrap();
    }
    assert!(once(first.as_mut()).is_pending());
    let earlier = Waker::from(older.clone());
    let mut cx = Context::from_waker(&earlier);
    assert!(second.as_mut().poll(&mut cx).is_pending());
    rx.try_recv().unwrap();
    assert_eq!(older.0.load(Ordering::Relaxed), 0);

    LocalExecutor::new().run_until(async {
        for _ in 0..DEFAULT_BUDGET {
            checkpoint().await;
        }
        let mut cx = Context::from_waker(&registered);
        let poll = assert_wakes!("ritsu::channel::send::overtaken_retry", older.0, 0, {
            third.as_mut().poll(&mut cx)
        });
        assert!(poll.is_pending());
        assert_eq!(Arc::strong_count(&fresh), 3);
        drop(third);
    });
    assert_eq!(Arc::strong_count(&fresh), 2);
    assert_eq!(Arc::strong_count(&payload), 1);
    assert_eq!(fresh.0.load(Ordering::Relaxed), 0);
    assert_eq!(tail.0.load(Ordering::Relaxed), 0);
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(())));
    // The next free place is the peer's, and it is told exactly once.
    let received = assert_wakes!("ritsu::channel::try_recv::next_seat", older.0, 1, {
        rx.try_recv().unwrap()
    });
    assert_eq!(*received, 1);
    assert_eq!(older.0.load(Ordering::Relaxed), 1);
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*rx.try_recv().unwrap(), 2);
    assert_eq!(once(last.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(*rx.try_recv().unwrap(), 4);
}

#[test]
fn exhausted_reader_withdraws_without_waking_an_overtaken_peer() {
    use ritsu::coop::{checkpoint, DEFAULT_BUDGET};

    struct Peer(AtomicUsize);
    impl Wake for Peer {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic!("older reader");
        }
    }

    let (tx, rx) = channel::bounded(1);
    let mut first = std::pin::pin!(rx.recv());
    let mut second = std::pin::pin!(rx.recv());
    let mut third = Box::pin(rx.recv());
    let mut last = std::pin::pin!(rx.recv());
    assert!(once(first.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    assert!(once(third.as_mut()).is_pending());
    assert!(once(last.as_mut()).is_pending());
    for value in 1..=3 {
        tx.try_send(value).unwrap();
        assert_eq!(rx.try_recv(), Ok(value));
    }

    // Two older requests lose their race first. A single new value
    // selects the oldest and leaves the second asleep until the retry.
    assert!(once(first.as_mut()).is_pending());
    let older = Arc::new(Peer(AtomicUsize::new(0)));
    let observer = Waker::from(older.clone());
    let mut cx = Context::from_waker(&observer);
    assert!(second.as_mut().poll(&mut cx).is_pending());
    tx.try_send(4).unwrap();
    assert_eq!(older.0.load(Ordering::Relaxed), 0);
    LocalExecutor::new().run_until(async {
        for _ in 0..DEFAULT_BUDGET {
            checkpoint().await;
        }
        let poll = assert_wakes!("ritsu::channel::recv::overtaken_retry", older.0, 0, {
            once(third.as_mut())
        });
        assert!(poll.is_pending());
        drop(third);
    });
    assert_eq!(once(first.as_mut()), Poll::Ready(Ok(4)));
    tx.try_send(5).unwrap();
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(5)));
    tx.try_send(6).unwrap();
    assert_eq!(once(last.as_mut()), Poll::Ready(Ok(6)));
    assert_eq!(older.0.load(Ordering::Relaxed), 1);
}

/// A woken receive that is never polled holds back one value and no more, also
/// when waits before and behind it were overtaken.
#[test]
fn a_stuck_receive_holds_back_one_value() {
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let (tx, rx) = channel::bounded(2);
    let mut stuck = std::pin::pin!(rx.recv());
    let mut second = std::pin::pin!(rx.recv());
    let mut third = std::pin::pin!(rx.recv());
    assert!(once(stuck.as_mut()).is_pending());
    assert!(once(second.as_mut()).is_pending());
    assert!(once(third.as_mut()).is_pending());
    // All three are woken and lose their value. The first is not polled again.
    for value in 1..=3 {
        tx.try_send(value).unwrap();
        assert_eq!(rx.try_recv(), Ok(value));
    }
    let woken = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(second.as_mut().poll(&mut cx).is_pending());
    assert!(third.as_mut().poll(&mut cx).is_pending());
    tx.try_send(4).unwrap();
    assert_eq!(woken.0.load(Ordering::Relaxed), 1);
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(4)));
    tx.try_send(5).unwrap();
    tx.try_send(6).unwrap();
    assert_eq!(woken.0.load(Ordering::Relaxed), 2);
    // The other value is kept for the stuck one, which is older.
    assert_eq!(once(stuck.as_mut()), Poll::Ready(Ok(5)));
    assert_eq!(once(third.as_mut()), Poll::Ready(Ok(6)));
}

#[test]
fn forwarded_wake_can_cancel_its_own_selected_channel_request() {
    use std::sync::{Mutex as Slot, Weak};

    struct Withdraw<F>(Weak<Slot<Option<F>>>);
    impl<F: Send + 'static> Wake for Withdraw<F> {
        fn wake(self: Arc<Self>) {
            let slot = self.0.upgrade().unwrap();
            let request = slot.lock().unwrap().take().unwrap();
            drop(request);
        }
    }
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn race<F: Future + Send + 'static>(request: F, select: impl FnOnce(&Waker)) {
        let slot = Arc::new(Slot::new(Some(Box::pin(request))));
        let waker = Waker::from(Arc::new(Withdraw(Arc::downgrade(&slot))));
        {
            let mut guard = slot.lock().unwrap();
            let request = guard.as_mut().unwrap().as_mut();
            assert!(request.poll(&mut Context::from_waker(&waker)).is_pending());
        }
        let tail = Arc::new(Count(AtomicUsize::new(0)));
        select(&Waker::from(tail.clone()));
        assert!(slot.lock().unwrap().is_none());
        assert_eq!(tail.0.load(Ordering::Relaxed), 1);
    }

    let (tx, rx) = channel::bounded(1);
    let mut first = Box::pin(rx.recv());
    let mut last = std::pin::pin!(rx.recv());
    assert!(once(first.as_mut()).is_pending());
    let other = rx.clone();
    race(async move { other.recv().await }, |tail| {
        let mut cx = Context::from_waker(tail);
        assert!(last.as_mut().poll(&mut cx).is_pending());
        tx.try_send(7).unwrap();
        drop(first);
    });
    assert_eq!(once(last.as_mut()), Poll::Ready(Ok(7)));

    tx.try_send(11).unwrap();
    let mut first = Box::pin(tx.send(12));
    let mut last = std::pin::pin!(tx.send(14));
    assert!(once(first.as_mut()).is_pending());
    let other = tx.clone();
    race(async move { other.send(13).await }, |tail| {
        let mut cx = Context::from_waker(tail);
        assert!(last.as_mut().poll(&mut cx).is_pending());
        assert_eq!(rx.try_recv(), Ok(11));
        drop(first);
    });
    assert_eq!(once(last.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(14));

    // A forwarded wake destroys the middle sender. Its payload failure
    // returns through wake() before the original sender retires its value.
    struct Bomb(u8, Arc<AtomicUsize>);
    impl Drop for Bomb {
        fn drop(&mut self) {
            self.1.fetch_add(1, Ordering::Relaxed);
            if !std::thread::panicking() {
                std::panic::panic_any(self.0);
            }
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = channel::bounded(1);
    assert!(tx.try_send(None).is_ok());
    let mut first = Box::pin(tx.send(Some(Bomb(1, drops.clone()))));
    let mut last = std::pin::pin!(tx.send(None));
    assert!(once(first.as_mut()).is_pending());
    let other = tx.clone();
    let middle = Some(Bomb(2, drops.clone()));
    race(async move { other.send(middle).await }, |tail| {
        let mut cx = Context::from_waker(tail);
        assert!(last.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(rx.try_recv(), Ok(None)));
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(first)));
        assert_eq!(failure.unwrap_err().downcast_ref::<u8>(), Some(&2));
    });
    assert_eq!(drops.load(Ordering::Relaxed), 2);
    assert!(matches!(once(last.as_mut()), Poll::Ready(Ok(()))));
    assert!(matches!(rx.try_recv(), Ok(None)));
}

#[test]
fn oneshot_reply_drop_preserves_first_panic() {
    use std::panic::{catch_unwind, panic_any};

    struct Reply(Arc<AtomicUsize>);
    impl Drop for Reply {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic_any(2u8);
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = ritsu::channel::oneshot::channel();
    assert!(tx.send(Reply(drops.clone())).is_ok());
    let error = catch_unwind(move || drop(rx)).unwrap_err();
    assert_eq!(error.downcast_ref::<u8>(), Some(&2));
    assert_eq!(drops.load(Ordering::Relaxed), 1);

    #[cfg(not(miri))]
    if !drop_child("oneshot_reply_drop_preserves_first_panic") {
        return;
    }

    let (tx, rx) = ritsu::channel::oneshot::channel();
    assert!(tx.send(Reply(drops.clone())).is_ok());
    let error = catch_unwind(move || {
        let _unread = rx;
        panic_any(1u8);
    })
    .unwrap_err();
    assert_eq!(error.downcast_ref::<u8>(), Some(&1));
    assert_eq!(drops.load(Ordering::Relaxed), 2);
}

// An unwind regression aborts the process, so isolate it from the test runner.
#[cfg(not(miri))]
fn drop_child(test: &str) -> bool {
    if std::env::var_os("RITSU_DROP_CHILD").is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env("RITSU_DROP_CHILD", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    false
}

struct PanicInput(Arc<AtomicUsize>);
impl Drop for PanicInput {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
        std::panic::panic_any(2u8);
    }
}

fn cancel_sender<F: Future + Send>(defer: bool, start: impl Fn(PanicInput) -> F) {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    let drops = Arc::new(AtomicUsize::new(0));
    for unwinding in [false, true] {
        let mut send = Box::pin(start(PanicInput(drops.clone())));
        if defer {
            LocalExecutor::new().run_until(async {
                for _ in 0..ritsu::coop::DEFAULT_BUDGET {
                    ritsu::coop::checkpoint().await;
                }
                assert!(once(send.as_mut()).is_pending());
            });
        }
        let error = catch_unwind(AssertUnwindSafe(move || {
            let _pending = send;
            if unwinding {
                panic_any(1u8);
            }
        }))
        .unwrap_err();
        let first = if unwinding { 1u8 } else { 2u8 };
        assert_eq!(error.downcast_ref::<u8>(), Some(&first));
    }
    assert_eq!(drops.load(Ordering::Relaxed), 2);
}

fn ticketless_sender(defer: bool) {
    let (tx, rx) = channel::bounded(1);
    cancel_sender(defer, |value| tx.send(value));
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn ticketless_sender_unpolled() {
    #[cfg(not(miri))]
    if !drop_child("ticketless_sender_unpolled") {
        return;
    }
    ticketless_sender(false);
}

#[test]
fn ticketless_sender_budget_deferred() {
    #[cfg(not(miri))]
    if !drop_child("ticketless_sender_budget_deferred") {
        return;
    }
    ticketless_sender(true);
}

#[test]
fn private_sender_priority() {
    #[cfg(not(miri))]
    if !drop_child("private_sender_priority") {
        return;
    }
    let (tx, rx) = channel::priority::bounded(1);
    for defer in [false, true] {
        cancel_sender(defer, |value| tx.send(3, value));
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    }
}

#[test]
fn private_sender_rendezvous() {
    #[cfg(not(miri))]
    if !drop_child("private_sender_rendezvous") {
        return;
    }
    let (tx, rx) = channel::rendezvous::channel();
    for defer in [false, true] {
        cancel_sender(defer, |value| tx.send(value));
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    }
}

#[cfg(target_has_atomic = "64")]
#[test]
fn private_sender_mailbox() {
    #[cfg(not(miri))]
    if !drop_child("private_sender_mailbox") {
        return;
    }
    let (tx, mut rx) = ritsu::internal::mailbox::channel();
    for defer in [false, true] {
        cancel_sender(defer, |value| tx.send(value));
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    }
}

#[test]
fn actor_input_tell() {
    #[cfg(not(miri))]
    if !drop_child("actor_input_tell") {
        return;
    }
    let (address, mut mailbox) = channel::actor::bounded::<_, ()>(1);
    for defer in [false, true] {
        cancel_sender(defer, |message| address.tell(message));
        assert!(matches!(mailbox.try_recv(), Err(TryRecvError::Empty)));
    }
}

#[test]
fn actor_input_request() {
    #[cfg(not(miri))]
    if !drop_child("actor_input_request") {
        return;
    }
    let (address, mut mailbox) = channel::actor::bounded::<_, ()>(1);
    for defer in [false, true] {
        cancel_sender(defer, |message| address.request(message));
        assert!(matches!(mailbox.try_recv(), Err(TryRecvError::Empty)));
    }
}

#[test]
fn actor_input_ask() {
    #[cfg(not(miri))]
    if !drop_child("actor_input_ask") {
        return;
    }
    let (address, mut mailbox) = channel::actor::bounded::<_, ()>(1);
    for defer in [false, true] {
        cancel_sender(defer, |message| address.ask(message));
        assert!(matches!(mailbox.try_recv(), Err(TryRecvError::Empty)));
    }
}

#[test]
fn sealed_actor_reply_can_drop_its_receiver_inside_the_wake() {
    use ritsu::channel::oneshot::Receiver;
    use std::sync::{Mutex as Slot, Weak};

    struct Cancel(Weak<Slot<Option<Receiver<PanicInput>>>>);
    impl Wake for Cancel {
        fn wake(self: Arc<Self>) {
            let slot = self.0.upgrade().unwrap();
            let receiver = slot.lock().unwrap().take().unwrap();
            drop(receiver);
        }
    }

    let (address, mut mailbox) = channel::actor::bounded(1);
    let mut receiver = LocalExecutor::new().run_until(address.request(9)).unwrap();
    let slot = Arc::new(Slot::new(None));
    let wake = Waker::from(Arc::new(Cancel(Arc::downgrade(&slot))));
    let mut cx = Context::from_waker(&wake);
    assert!(Pin::new(&mut receiver).poll(&mut cx).is_pending());
    *slot.lock().unwrap() = Some(receiver);
    drop(wake);

    assert!(mailbox.close());
    let request = mailbox.try_recv().unwrap();
    assert_eq!(request.message, 9);
    let drops = Arc::new(AtomicUsize::new(0));
    let reply = request.reply.unwrap();
    assert!(reply.send(PanicInput(drops.clone())).is_ok());
    assert!(slot.lock().unwrap().is_none());
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(Arc::weak_count(&slot), 0);
    assert!(matches!(mailbox.try_recv(), Err(TryRecvError::Closed)));
}

#[test]
fn final_endpoints_share_one_wake_and_one_payload_retirement() {
    struct Fail(Arc<AtomicUsize>);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
            std::panic::panic_any(1u8);
        }
    }

    // Forget just an inline request with no payload. Its observer stays
    // in the channel, so either final endpoint can win the wake.
    fn leave<F: Future + Unpin>(mut request: F, wake: &Waker) {
        let mut cx = Context::from_waker(wake);
        assert!(Pin::new(&mut request).poll(&mut cx).is_pending());
        std::mem::forget(request);
    }

    fn run<T, R>(
        (mut tx, rx): (T, R),
        writer_first: bool,
        register: impl FnOnce(&mut T, PanicInput, &Waker),
    ) {
        let drops = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let wake = Waker::from(Arc::new(Fail(calls.clone())));
        register(&mut tx, PanicInput(drops.clone()), &wake);
        drop(wake);
        let mut sender = Some(tx);
        if writer_first {
            drop(sender.take());
            assert_eq!(calls.load(Ordering::Relaxed), 1);
            assert_eq!(drops.load(Ordering::Relaxed), 0);
        }
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(rx)));
        assert_eq!(failure.unwrap_err().downcast_ref::<u8>(), Some(&2));
        drop(sender);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(Arc::strong_count(&calls), 1);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }

    for first in [false, true] {
        run(channel::spsc::bounded(1), first, |tx, value, wake| {
            assert!(tx.try_send(Some(value)).is_ok());
            leave(tx.send(None), wake);
        });
        run(channel::mpsc::bounded(1), first, |tx, value, wake| {
            assert!(tx.try_send(Some(value)).is_ok());
            leave(tx.send(None), wake);
        });
        run(channel::bounded(1), first, |tx, value, wake| {
            assert!(tx.try_send(Some(value)).is_ok());
            leave(tx.send(None), wake);
        });
    }
}

#[test]
fn readers_can_drain_after_both_commit_and_final_close_callbacks_fail() {
    struct Fail(AtomicUsize);
    impl Wake for Fail {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic!("wake");
        }
    }

    let (tx, rx) = channel::bounded(1);
    let clone = tx.clone();
    let mut first = std::pin::pin!(rx.recv());
    let mut second = std::pin::pin!(rx.recv());
    let observer = Arc::new(Fail(AtomicUsize::new(0)));
    let wake = Waker::from(observer.clone());
    let mut cx = Context::from_waker(&wake);
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    drop(tx);
    assert_eq!(observer.0.load(Ordering::Relaxed), 0);
    clone.try_send(31).unwrap();
    let mut owner = clone;
    for replace in [false, true, true, false] {
        let next = owner.clone();
        if replace {
            owner = next;
        } else {
            drop(next);
        }
        assert_eq!(observer.0.load(Ordering::Relaxed), 1);
    }
    drop(owner);
    assert_eq!(observer.0.load(Ordering::Relaxed), 2);
    drop(wake);
    assert_eq!(Arc::strong_count(&observer), 1);

    // A failed wake does not promise another poll. Supply both turns
    // explicitly and let the close callback's owner poll first.
    assert_eq!(once(second.as_mut()), Poll::Ready(Ok(31)));
    assert_eq!(once(first.as_mut()), Poll::Ready(Err(channel::RecvError)));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

mod exclusive_orphan {
    use super::*;

    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    impl Count {
        fn polls(&self) -> usize {
            self.0.load(Ordering::Relaxed)
        }
    }

    fn pending<F: Future + Unpin>(future: &mut F, calls: &Arc<Count>) {
        let wake = Waker::from(calls.clone());
        let mut cx = Context::from_waker(&wake);
        assert!(Pin::new(future).poll(&mut cx).is_pending());
    }

    fn forget<F: Future + Unpin>(mut future: F, calls: &Arc<Count>) {
        pending(&mut future, calls);
        std::mem::forget(future);
    }

    #[test]
    fn mpsc_receiver_replaces_a_forgotten_registration() {
        let (tx, mut rx) = channel::mpsc::bounded(1);
        let old = Arc::new(Count::default());
        let live = Arc::new(Count::default());
        forget(rx.recv(), &old);
        let mut current = rx.recv();
        pending(&mut current, &live);
        tx.try_send(7).unwrap();
        assert_eq!(live.polls(), 1);
        assert_eq!(old.polls(), 0);
        assert_eq!(Arc::strong_count(&old), 1);
        assert_eq!(once(Pin::new(&mut current)), Poll::Ready(Ok(7)));
    }

    #[test]
    fn spsc_sender_replaces_a_forgotten_registration() {
        let (mut tx, mut rx) = channel::spsc::bounded(1);
        let old = Arc::new(Count::default());
        let live = Arc::new(Count::default());
        tx.try_send(7).unwrap();
        forget(tx.send(8), &old);
        let mut current = tx.send(9);
        pending(&mut current, &live);
        assert_eq!(rx.try_recv(), Ok(7));
        assert_eq!(live.polls(), 1);
        assert_eq!(old.polls(), 0);
        assert_eq!(Arc::strong_count(&old), 1);
        assert_eq!(once(Pin::new(&mut current)), Poll::Ready(Ok(())));
        assert_eq!(rx.try_recv(), Ok(9));
    }

    #[test]
    fn recovered_writer_returns_its_own_input_on_close() {
        let (mut tx, mut rx) = channel::spsc::bounded(1);
        tx.try_send(Some(Arc::new(1))).unwrap();
        let old = Arc::new(Count::default());
        forget(tx.send(None), &old);
        let input = Arc::new(3);
        let mut send = tx.send(Some(input.clone()));
        assert!(once(Pin::new(&mut send)).is_pending());
        assert_eq!(Arc::strong_count(&old), 1);
        rx.close();
        let Poll::Ready(Err(error)) = once(Pin::new(&mut send)) else {
            panic!("lost input")
        };
        assert!(Arc::ptr_eq(&input, &error.0.unwrap()));
        rejects_repoll(Pin::new(&mut send));
        drop(send);
        assert_eq!(*rx.try_recv().unwrap().unwrap(), 1);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn spsc_receiver_can_cancel_a_replacement_before_the_next_wait() {
        let (mut tx, mut rx) = channel::spsc::bounded(1);
        let old = Arc::new(Count::default());
        let live = Arc::new(Count::default());
        forget(rx.recv(), &old);
        pending(&mut rx.recv(), &live);
        assert_eq!(Arc::strong_count(&old), 1);
        assert_eq!(Arc::strong_count(&live), 1);
        let mut current = rx.recv();
        pending(&mut current, &live);
        tx.try_send(8).unwrap();
        assert_eq!(old.polls(), 0);
        assert_eq!(live.polls(), 1);
        assert_eq!(once(Pin::new(&mut current)), Poll::Ready(Ok(8)));
    }

    #[test]
    fn an_already_selected_or_orphaned_call_does_not_reserve_a_value() {
        let (mut tx, mut rx) = channel::spsc::bounded(1);
        let old = Arc::new(Count::default());
        forget(rx.recv(), &old);
        tx.try_send(1).unwrap();
        assert_eq!(old.polls(), 1);
        assert_eq!(once(Pin::new(&mut rx.recv())), Poll::Ready(Ok(1)));
        tx.try_send(2).unwrap();
        let mut prior = tx.send(3);
        pending(&mut prior, &old);
        assert_eq!(rx.try_recv(), Ok(2));
        assert_eq!(old.polls(), 2);
        std::mem::forget(prior);
        tx.try_send(4).unwrap();
        assert_eq!(rx.try_recv(), Ok(4));
        forget(rx.recv(), &old);
        drop(tx);
        assert_eq!(old.polls(), 3);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    }
}

#[test]
fn blocking_unpolled_capture() {
    #[cfg(not(miri))]
    if !drop_child("blocking_unpolled_capture") {
        return;
    }
    let pool = ritsu::blocking::Pool::new(1, 1).unwrap();
    cancel_sender(false, |value| pool.submit_wait(move || drop(value)));
    let next = pool.submit(|| 42).unwrap();
    pool.shutdown();
    assert_eq!(LocalExecutor::new().run_until(next), Ok(42));
}

#[test]
fn detached_batch_survives_a_writer_that_closes_the_queue_and_panics() {
    struct Close(channel::Sender<Arc<()>>, AtomicUsize);
    impl Wake for Close {
        fn wake(self: Arc<Self>) {
            if self.0.close() {
                self.1.fetch_add(1, Ordering::Relaxed);
            }
            panic!("writer failed after closing");
        }
    }

    let (tx, rx) = channel::bounded(2);
    let observer = Arc::new(Close(tx.clone(), AtomicUsize::new(0)));
    let waker = Waker::from(observer.clone());
    let values = [Arc::new(()), Arc::new(()), Arc::new(())];
    tx.try_send(values[0].clone()).unwrap();
    tx.try_send(values[1].clone()).unwrap();
    let mut send = std::pin::pin!(tx.send(values[2].clone()));
    assert!(send
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());

    let mut batch = std::collections::VecDeque::new();
    rx.recv_batch_blocking(&mut batch).unwrap();
    assert_eq!(observer.1.load(Ordering::Relaxed), 1);
    assert_eq!(batch.len(), 2);
    assert!(Arc::ptr_eq(&batch[0], &values[0]));
    assert!(Arc::ptr_eq(&batch[1], &values[1]));
    let Poll::Ready(Err(error)) = once(send.as_mut()) else {
        panic!("closed writer lost the pending value")
    };
    assert!(Arc::ptr_eq(&error.0, &values[2]));
    drop(error);
    drop(batch);
    for value in &values {
        assert_eq!(Arc::strong_count(value), 1);
    }
}

#[test]
fn last_owned_guard_preserves_an_outer_failure() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    #[cfg(not(miri))]
    if !drop_child("last_owned_guard_preserves_an_outer_failure") {
        return;
    }

    fn check<G>(acquire: impl Fn(PanicInput) -> G) {
        let drops = Arc::new(AtomicUsize::new(0));
        for unwinding in [false, true] {
            let guard = acquire(PanicInput(drops.clone()));
            let error = catch_unwind(AssertUnwindSafe(move || {
                let held = guard;
                if unwinding {
                    panic_any(1u8);
                }
                drop(held);
            }))
            .unwrap_err();
            let expected = if unwinding { 1 } else { 2 };
            assert_eq!(error.downcast_ref::<u8>(), Some(&expected));
        }
        assert_eq!(drops.load(Ordering::Relaxed), 2);
    }

    check(|v| Arc::new(Mutex::new(v)).try_lock_owned().unwrap());
    check(|v| Arc::new(RwLock::new(v)).try_read_owned().unwrap());
    check(|v| Arc::new(RwLock::new(v)).try_write_owned().unwrap());
    let local = LocalExecutor::new();
    check(|v| local.run_until(Arc::new(Mutex::new(v)).lock_owned()));
    check(|v| local.run_until(Arc::new(RwLock::new(v)).read_owned()));
    check(|v| local.run_until(Arc::new(RwLock::new(v)).write_owned()));
}

#[test]
fn last_owned_lock_call_survives_cancellation_before_and_after_poll() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    #[cfg(not(miri))]
    if !drop_child("last_owned_lock_call_survives_cancellation_before_and_after_poll") {
        return;
    }

    fn check<F: Future + Send + 'static, G>(future: F, held: Option<G>, unwinding: bool) {
        let mut pending = Box::pin(future);
        if let Some(guard) = held {
            assert!(once(pending.as_mut()).is_pending());
            drop(guard);
        }
        let error = catch_unwind(AssertUnwindSafe(move || {
            let call = pending;
            if unwinding {
                panic_any(1u8);
            }
            drop(call);
        }))
        .unwrap_err();
        let expected = if unwinding { 1 } else { 2 };
        assert_eq!(error.downcast_ref::<u8>(), Some(&expected));
    }

    let drops = Arc::new(AtomicUsize::new(0));
    for poll in [false, true] {
        for unwind in [false, true] {
            let lock = Arc::new(Mutex::new(PanicInput(drops.clone())));
            let held = poll.then(|| lock.clone().try_lock_owned().unwrap());
            check(lock.lock_owned(), held, unwind);
            let lock = Arc::new(RwLock::new(PanicInput(drops.clone())));
            let held = poll.then(|| lock.clone().try_write_owned().unwrap());
            check(lock.read_owned(), held, unwind);
            let lock = Arc::new(RwLock::new(PanicInput(drops.clone())));
            let held = poll.then(|| lock.clone().try_read_owned().unwrap());
            check(lock.write_owned(), held, unwind);
        }
    }
    assert_eq!(drops.load(Ordering::Relaxed), 12);
}

#[test]
fn last_owned_guard_finishes_handoff_before_a_failing_callback() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    #[cfg(not(miri))]
    if !drop_child("last_owned_guard_finishes_handoff_before_a_failing_callback") {
        return;
    }

    struct Cancel<F>(std::sync::Mutex<Option<Pin<Box<F>>>>);
    impl<F: Send + 'static> Wake for Cancel<F> {
        fn wake(self: Arc<Self>) {
            let pending = self.0.lock().unwrap().take().unwrap();
            drop(pending);
            panic_any(1u8);
        }
    }

    fn handoff<G, F: Future + Send + 'static>(held: G, call: F) {
        let callback = Arc::new(Cancel(std::sync::Mutex::new(None)));
        let waker = Waker::from(callback.clone());
        let mut next = Box::pin(call);
        assert!(next
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        *callback.0.lock().unwrap() = Some(next);
        let error = catch_unwind(AssertUnwindSafe(|| drop(held))).unwrap_err();
        assert_eq!(error.downcast_ref::<u8>(), Some(&1));
        assert!(callback.0.lock().unwrap().is_none());
    }

    // The callback cancels the only other owner. Releasing the field
    // after the callback fails will now run the payload destructor.
    let drops = Arc::new(AtomicUsize::new(0));
    let mutex = Arc::new(Mutex::new(PanicInput(drops.clone())));
    let guard = mutex.clone().try_lock_owned().unwrap();
    handoff(guard, mutex.lock_owned());
    let read = Arc::new(RwLock::new(PanicInput(drops.clone())));
    let guard = read.clone().try_read_owned().unwrap();
    handoff(guard, read.write_owned());
    let write = Arc::new(RwLock::new(PanicInput(drops.clone())));
    let guard = write.clone().try_write_owned().unwrap();
    handoff(guard, write.read_owned());
    assert_eq!(drops.load(Ordering::Relaxed), 3);
}

#[test]
fn unpolled_shared_job_preserves_the_outer_panic() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    #[cfg(not(miri))]
    if !drop_child("unpolled_shared_job_preserves_the_outer_panic") {
        return;
    }

    let drops = Arc::new(AtomicUsize::new(0));
    for unwinding in [false, true] {
        let input = PanicInput(drops.clone());
        let error = catch_unwind(AssertUnwindSafe(move || {
            let job = ritsu::blocking::spawn(move || drop(input));
            if unwinding {
                panic_any(1u8);
            }
            drop(job);
        }))
        .unwrap_err();
        let expected = if unwinding { 1 } else { 2 };
        assert_eq!(error.downcast_ref::<u8>(), Some(&expected));
    }
    assert_eq!(drops.load(Ordering::Relaxed), 2);
}
