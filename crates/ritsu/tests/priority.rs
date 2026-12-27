use ritsu::{
    channel::{priority::bounded, SendError, TryRecvError, TrySendError},
    LocalExecutor,
};
use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

#[test]
fn highest_priority_first_fifo_ties_and_drain_after_close() {
    let (tx, rx) = bounded(5);
    for (p, v) in [(0, 1), (255, 2), (41, 3), (255, 4), (0, 5)] {
        tx.try_send(p, v).unwrap();
    }
    assert_eq!(tx.try_send(255, 6), Err(TrySendError::Full(6)));
    assert!(rx.close());
    assert_eq!(tx.try_send(255, 7), Err(TrySendError::Closed(7)));
    for pair in [(255, 2), (255, 4), (41, 3), (0, 1), (0, 5)] {
        assert_eq!(rx.try_recv(), Ok(pair));
    }
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

#[test]
fn cancelled_send_and_receive_leave_capacity_and_data_available() {
    let (tx, rx) = bounded(1);
    let cx = &mut Context::from_waker(Waker::noop());
    {
        let mut a = std::pin::pin!(rx.recv());
        assert!(a.as_mut().poll(cx).is_pending());
        tx.try_send(1, 1).unwrap();
    }
    {
        let mut b = std::pin::pin!(tx.send(2, 2));
        assert!(b.as_mut().poll(cx).is_pending());
        assert_eq!(rx.try_recv(), Ok((1, 1)));
    }
    assert!(rx.is_empty());
    tx.try_send(0, 3).unwrap();
    let mut c = std::pin::pin!(tx.send(7, 4));
    assert!(c.as_mut().poll(cx).is_pending());
    drop(rx);
    assert_eq!(c.as_mut().poll(cx), Poll::Ready(Err(SendError(4))));
    assert!(tx.is_empty());
}

#[test]
fn competing_senders_preserve_per_priority_order() {
    let (tx, rx) = bounded(3);
    let limit = if cfg!(miri) { 3 } else { 256 };
    std::thread::scope(|scope| {
        for priority in [0, 1] {
            let tx = tx.clone();
            scope.spawn(move || {
                let driver = LocalExecutor::new();
                for i in 0..limit {
                    driver.run_until(tx.send(priority, i)).unwrap();
                }
            });
        }
        drop(tx);
        let driver = LocalExecutor::new();
        let mut seen = [0; 2];
        while let Ok((p, i)) = driver.run_until(rx.recv()) {
            assert_eq!(seen[p as usize], i);
            seen[p as usize] += 1;
        }
        assert_eq!(seen, [limit, limit]);
    });
}

#[test]
fn last_receiver_drops_retained_items_outside_the_lock() {
    struct Item(ritsu::channel::priority::Sender<Item>);
    impl Drop for Item {
        fn drop(&mut self) {
            assert!(self.0.is_closed());
        }
    }
    let (tx, rx) = bounded(3);
    assert!(tx.try_send(1, Item(tx.clone())).is_ok());
    assert!(tx.close());
    drop(rx);
    assert!(tx.is_empty());
}

#[test]
fn blocked_attempts_leave_the_budget_for_a_ready_sibling() {
    let (tx, rx) = bounded(1);
    LocalExecutor::new().run_until(async {
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..ritsu::coop::DEFAULT_BUDGET {
            assert!(std::pin::pin!(rx.recv())
                .as_mut()
                .poll(&mut cx)
                .is_pending());
        }
        let mut send = std::pin::pin!(tx.send(1, 7));
        assert_eq!(send.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        for _ in 0..ritsu::coop::DEFAULT_BUDGET {
            let mut blocked = std::pin::pin!(tx.send(2, 8));
            assert!(blocked.as_mut().poll(&mut cx).is_pending());
        }
        let mut recv = std::pin::pin!(rx.recv());
        assert_eq!(recv.as_mut().poll(&mut cx), Poll::Ready(Ok((1, 7))));
    });
}

#[test]
fn top_priority_arrivals_cannot_extend_the_accepted_prefix() {
    for count in 1..=8 {
        let (tx, rx) = bounded(count + 1);
        tx.try_send(0, 0).unwrap();
        for i in 1..=count {
            tx.try_send(255, i).unwrap();
        }
        for i in 1..=count {
            assert_eq!(rx.try_recv(), Ok((255, i)));
            tx.try_send(255, count + i).unwrap();
        }
    }
}

#[test]
fn last_receiver_visits_each_priority_key_after_callback_panics() {
    use std::sync::Mutex;

    struct Item<'a>(usize, &'a Mutex<Vec<usize>>);
    impl Drop for Item<'_> {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
            if self.0 != 0 {
                std::panic::panic_any(self.0);
            }
        }
    }

    let log = Mutex::new(Vec::new());
    let (tx, rx) = bounded(4);
    for (value, priority) in [(0, 1), (1, 2), (2, 3), (3, 2)] {
        assert!(tx.try_send(priority, Item(value, &log)).is_ok());
    }
    let failure = std::panic::catch_unwind(|| drop(rx)).unwrap_err();
    assert_eq!(failure.downcast_ref::<usize>(), Some(&2));
    assert_eq!(*log.lock().unwrap(), [2, 1, 3, 0]);
    assert!(tx.is_empty());
    assert!(tx.is_closed());
}
