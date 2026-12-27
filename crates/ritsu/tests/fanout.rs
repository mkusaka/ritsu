use ritsu::{
    channel::{
        broadcast::{self, RecvError, TryRecvError},
        watch,
    },
    LocalExecutor,
};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Waker},
};

#[test]
fn bounded_history_reports_exact_loss_and_drains_after_close() {
    let (tx, mut slow) = broadcast::channel(2);
    let mut fast = slow.clone();
    for n in 0..5 {
        assert_eq!(tx.send(n).unwrap(), 2);
        assert_eq!(*fast.try_recv().unwrap(), n);
    }
    let mut late = tx.subscribe();
    assert_eq!(late.try_recv(), Err(TryRecvError::Empty));
    assert!(tx.close());
    assert!(!tx.close());
    assert_eq!(tx.send(9).unwrap_err().0, 9);
    assert_eq!(slow.try_recv(), Err(TryRecvError::Lagged(3)));
    for n in [3, 4] {
        assert_eq!(*slow.try_recv().unwrap(), n);
    }
    for cursor in [&mut slow, &mut fast, &mut late] {
        assert_eq!(cursor.try_recv(), Err(TryRecvError::Closed));
    }
}

#[test]
fn dropped_receive_and_subscription_refill_do_not_alias_cursors() {
    let (tx, mut rx) = broadcast::channel(1);
    assert!(std::pin::pin!(rx.recv())
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    tx.send(4).unwrap();
    assert_eq!(*rx.try_recv().unwrap(), 4);
    drop(rx);
    assert_eq!(tx.receiver_count(), 0);
    assert_eq!(tx.send(5).unwrap_err().0, 5);
    let mut next = tx.subscribe();
    tx.send(6).unwrap();
    drop(tx);
    let driver = LocalExecutor::new();
    assert_eq!(*driver.run_until(next.recv()).unwrap(), 6);
    assert_eq!(driver.run_until(next.recv()), Err(RecvError::Closed));
}

#[test]
fn watch_readers_hold_immutable_snapshots_across_updates() {
    struct Value(usize);
    let (tx, mut a) = watch::channel(Value(1));
    let original = a.latest();
    let mut b = a.clone();
    assert!(std::pin::pin!(a.changed())
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert!(tx.send(Value(2)).is_ok());
    assert!(tx.send(Value(3)).is_ok());
    let mut late = tx.subscribe();
    assert_eq!(late.latest().0, 3);
    assert_eq!(a.latest().0, 3);
    drop(tx);
    let driver = LocalExecutor::new();
    let left = driver.run_until(a.changed()).unwrap();
    let right = driver.run_until(b.changed()).unwrap();
    assert_eq!(original.0, 1);
    assert!(Arc::ptr_eq(&left, &right));
    assert!(driver.run_until(a.changed()).is_err());
    assert!(driver.run_until(late.changed()).is_err());
}

#[test]
fn two_senders_publish_one_total_order_to_independent_receivers() {
    let count = if cfg!(miri) { 3 } else { 128 };
    let (tx, mut a) = broadcast::channel(count * 2);
    let mut b = a.clone();
    std::thread::scope(|scope| {
        for id in 0..2 {
            let tx = tx.clone();
            scope.spawn(move || {
                for n in 0..count {
                    tx.send((id, n)).unwrap();
                }
            });
        }
    });
    drop(tx);
    let mut expected = [0; 2];
    for _ in 0..count * 2 {
        let v = a.try_recv().unwrap();
        assert!(Arc::ptr_eq(&v, &b.try_recv().unwrap()));
        assert_eq!(v.1, expected[v.0]);
        expected[v.0] += 1;
    }
    assert_eq!(expected, [count; 2]);
}

#[test]
fn evicted_payload_can_reenter_its_publisher() {
    struct Probe(Option<broadcast::Sender<Probe>>);
    impl Drop for Probe {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                assert_eq!(sender.receiver_count(), 1);
            }
        }
    }
    let (tx, _rx) = broadcast::channel(1);
    assert!(tx.send(Probe(Some(tx.clone()))).is_ok());
    assert!(tx.send(Probe(None)).is_ok());
}

#[test]
fn broadcast_releases_each_value_on_its_last_read() {
    let (tx, mut a) = broadcast::channel(4);
    tx.send(1).unwrap();
    tx.send(2).unwrap();
    let mut b = a.clone();
    let _late = tx.subscribe();
    let first = a.try_recv().unwrap();
    let weak = Arc::downgrade(&first);
    drop(first);
    assert_eq!(weak.strong_count(), 1);
    let second = a.try_recv().unwrap();
    assert_eq!(Arc::strong_count(&second), 2);
    tx.close();
    let driver = LocalExecutor::new();
    assert_eq!(*driver.run_until(b.recv()).unwrap(), 1);
    assert_eq!(weak.strong_count(), 0);
    assert_eq!(Arc::strong_count(&second), 2);
    assert_eq!(*driver.run_until(b.recv()).unwrap(), 2);
    assert_eq!(Arc::strong_count(&second), 1);
}

#[test]
fn dropping_the_last_lagging_cursor_reclaims_only_its_unread_prefix() {
    let (tx, mut a) = broadcast::channel(3);
    let mut b = a.clone();
    for n in 0..6 {
        tx.send(n).unwrap();
    }
    let mut lagging_copy = b.clone();
    assert_eq!(b.try_recv(), Err(TryRecvError::Lagged(3)));
    assert_eq!(a.try_recv(), Err(TryRecvError::Lagged(3)));
    let first = a.try_recv().unwrap();
    let second = a.try_recv().unwrap();
    let tail = a.clone();
    drop(b);
    assert_eq!(Arc::strong_count(&first), 2);
    assert_eq!(lagging_copy.try_recv(), Err(TryRecvError::Lagged(3)));
    drop(lagging_copy);
    assert_eq!(Arc::strong_count(&first), 1);
    assert_eq!(Arc::strong_count(&second), 1);
    let last = a.try_recv().unwrap();
    assert_eq!(*last, 5);
    assert_eq!(Arc::strong_count(&last), 2);
    drop(tail);
    assert_eq!(Arc::strong_count(&last), 1);
}

#[test]
fn reclaimed_broadcast_prefix_runs_destructors_outside_the_history_lock() {
    struct Entry(
        broadcast::Sender<Entry>,
        Arc<std::sync::atomic::AtomicUsize>,
    );
    impl Drop for Entry {
        fn drop(&mut self) {
            let _ = self.0.receiver_count();
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let (tx, lagging) = broadcast::channel(3);
    let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for _ in 0..3 {
        assert!(tx.send(Entry(tx.clone(), drops.clone())).is_ok());
    }
    let _late = tx.subscribe();
    drop(lagging);
    assert_eq!(drops.load(std::sync::atomic::Ordering::Relaxed), 3);
}

#[test]
fn receiver_boundaries_match_the_live_cursor_set_after_mixed_operations() {
    for capacity in [1, 2, 5] {
        let (tx, first) = broadcast::channel(capacity);
        let mut readers = vec![(first, 0usize)];
        let mut published = Vec::new();
        let mut seed = 73usize;
        for _ in 0..if cfg!(miri) { 24 } else { 4096 } {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let end = published.len();
            let index = (seed >> 8) % readers.len().max(1);
            match seed % 9 {
                _ if readers.is_empty() => readers.push((tx.subscribe(), end)),
                0..=2 => {
                    let value = Arc::new(end);
                    published.push(Arc::downgrade(&value));
                    assert_eq!(tx.send(value).unwrap(), readers.len());
                }
                3 if readers.len() < 6 => readers.push((tx.subscribe(), end)),
                4 if readers.len() < 6 => readers.push(readers[index].clone()),
                5 => drop(readers.swap_remove(index)),
                _ => {
                    let (receiver, seen) = &mut readers[index];
                    let start = end.saturating_sub(capacity);
                    if *seen < start {
                        let skipped = (start - *seen) as u64;
                        assert_eq!(receiver.try_recv(), Err(TryRecvError::Lagged(skipped)));
                        *seen = start;
                    } else if *seen < end {
                        assert_eq!(**receiver.try_recv().unwrap(), *seen);
                        *seen += 1;
                    } else {
                        assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));
                    }
                }
            }
            let oldest = readers.iter().map(|r| r.1).min().unwrap_or(published.len());
            let retained = oldest.max(published.len().saturating_sub(capacity));
            for (i, item) in published.iter().enumerate().rev().take(capacity + 1) {
                assert_eq!(item.strong_count(), usize::from(i >= retained));
            }
        }
    }
}

#[test]
fn watch_updates_without_receivers_reach_later_subscribers() {
    let (tx, rx) = watch::channel(1);
    drop(rx);
    // send reports that nobody listens and keeps the current value.
    assert_eq!(tx.send(2).unwrap_err().0, 2);
    assert_eq!(*tx.latest(), 1);
    assert_eq!(*tx.send_replace(3).unwrap(), 1);
    assert_eq!(*tx.subscribe().latest(), 3);
    assert!(tx.send_modify(|value| *value += 1));
    let mut late = tx.subscribe();
    assert_eq!(*late.latest(), 4);
    assert!(tx.send_modify(|value| *value += 1));
    let driver = LocalExecutor::new();
    assert_eq!(*driver.run_until(late.changed()).unwrap(), 5);
    assert!(tx.close());
    assert_eq!(tx.send_replace(6).unwrap_err().0, 6);
    assert!(!tx.send_modify(|_| panic!("closed channels are not modified")));
    assert_eq!(*tx.latest(), 5);
}

#[test]
fn watch_modification_runs_unlocked_and_retries_after_a_conflict() {
    let (tx, _rx) = watch::channel(vec![0]);
    let mut runs = 0;
    assert!(tx.send_modify(|value| {
        runs += 1;
        if runs == 1 {
            // A conflicting update from inside must not deadlock or be lost.
            tx.send_replace(vec![7]).unwrap();
        }
        value.push(1);
    }));
    assert_eq!(runs, 2);
    assert_eq!(*tx.latest(), [7, 1]);

    let (tx, rx) = watch::channel(0u32);
    drop(rx);
    let count = if cfg!(miri) { 5 } else { 500 };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..count {
                    assert!(tx.send_modify(|value| *value += 1));
                }
            });
        }
    });
    assert_eq!(*tx.latest(), 4 * count);
}

#[test]
fn broadcast_retirement_keeps_the_first_failure_and_visits_the_whole_batch() {
    struct Entry(u8, Arc<std::sync::Mutex<Vec<u8>>>);
    impl Drop for Entry {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
            if self.0 == 0 || self.0 == 2 {
                std::panic::panic_any(self.0);
            }
        }
    }

    for final_reader in [true, false] {
        let (tx, slow) = broadcast::channel(5);
        let mut fast = (!final_reader).then(|| slow.clone());
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        for n in 0..5 {
            assert!(tx.send(Entry(n, log.clone())).is_ok());
        }
        let mut held = None;
        if let Some(cursor) = fast.as_mut() {
            drop(cursor.try_recv().unwrap());
            held = Some(cursor.try_recv().unwrap());
            drop(cursor.try_recv().unwrap());
            drop(cursor.try_recv().unwrap());
        }
        assert!(log.lock().unwrap().is_empty());
        let error = std::panic::catch_unwind(|| drop(slow)).unwrap_err();
        assert_eq!(error.downcast_ref::<u8>(), Some(&0));
        if let Some(mut cursor) = fast {
            assert_eq!(*log.lock().unwrap(), [0, 2, 3]);
            assert_eq!(cursor.try_recv().unwrap().0, 4);
            drop(held);
            assert_eq!(*log.lock().unwrap(), [0, 2, 3, 4, 1]);
        } else {
            assert_eq!(*log.lock().unwrap(), [0, 1, 2, 3, 4]);
        }
    }
}

#[test]
fn stale_watch_input_retires_outside_the_lock_before_retry() {
    #[derive(Clone)]
    struct Entry {
        value: u8,
        publish_on_drop: Option<watch::Sender<Entry>>,
    }

    fn plain(value: u8) -> Entry {
        Entry {
            value,
            publish_on_drop: None,
        }
    }

    impl Drop for Entry {
        fn drop(&mut self) {
            if let Some(tx) = self.publish_on_drop.take() {
                assert!(tx.send_replace(plain(7)).is_ok());
            }
        }
    }

    let (tx, rx) = watch::channel(plain(1));
    drop(rx);
    let mut seen = Vec::new();
    assert!(tx.send_modify(|entry| {
        seen.push(entry.value);
        if seen.len() == 1 {
            entry.publish_on_drop = Some(tx.clone());
            assert!(tx.send_replace(plain(3)).is_ok());
        }
        entry.value += 1;
    }));
    assert_eq!(seen, [1, 7]);
    assert_eq!(tx.latest().value, 8);
}

#[test]
fn closing_after_a_conflicting_watch_update_preserves_the_newer_value() {
    let (tx, mut rx) = watch::channel(1);
    let mut calls = 0;
    assert!(!tx.send_modify(|value| {
        calls += 1;
        assert_eq!(*tx.send_replace(7).unwrap(), 1);
        assert!(tx.close());
        *value = 11;
    }));
    assert_eq!(calls, 1);
    assert_eq!(*tx.latest(), 7);
    let ex = LocalExecutor::new();
    assert_eq!(*ex.run_until(rx.changed()).unwrap(), 7);
    assert!(ex.run_until(rx.changed()).is_err());
}
