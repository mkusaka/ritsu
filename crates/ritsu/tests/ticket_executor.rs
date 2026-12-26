#![cfg(target_has_atomic = "64")]
use ritsu::ticket_executor::{TicketExecutor, CAPACITY};
use std::{
    cell::Cell,
    future::{pending, poll_fn, ready},
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    sync::{mpsc, Arc, Barrier},
    task::{Poll, Waker},
    thread,
};

#[test]
fn full_queue_rejects_without_polling_and_coalesces_fanout() {
    let mut ex = TicketExecutor::new();
    let (tx, rx) = mpsc::channel();
    let count = Rc::new(Cell::new(0));
    for _ in 0..CAPACITY {
        let (mut first, tx, count) = (true, tx.clone(), count.clone());
        assert!(ex
            .try_spawn(poll_fn(move |cx| {
                count.set(count.get() + 1);
                if std::mem::take(&mut first) {
                    tx.send(cx.waker().clone()).unwrap();
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }))
            .is_ok());
    }
    let rejected = ex.try_spawn(ready(())).err().unwrap();
    while ex.try_tick() {}
    assert_eq!(count.get(), CAPACITY);
    let wakes: Vec<_> = rx.try_iter().collect();
    assert_eq!(wakes.len(), CAPACITY);
    thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                for _ in 0..128 {
                    for w in &wakes {
                        w.wake_by_ref()
                    }
                }
            });
        }
    });
    ex.run();
    assert_eq!(count.get(), 2 * CAPACITY);
    assert!(ex.try_spawn(rejected).is_ok());
    ex.run();
}

#[test]
fn completion_racing_wake_quarantines_slot_until_drained() {
    let mut ex = TicketExecutor::new();
    let (tx, rx) = mpsc::channel::<Waker>();
    let sync = Arc::new(Barrier::new(2));
    let ack = sync.clone();
    let worker = thread::spawn(move || {
        let stale = rx.recv().unwrap();
        stale.wake_by_ref();
        ack.wait();
        stale
    });
    let old = ex
        .try_spawn(poll_fn(move |cx| {
            tx.send(cx.waker().clone()).unwrap();
            sync.wait();
            Poll::Ready(())
        }))
        .ok()
        .unwrap();
    assert!(ex.try_tick());
    let stale = worker.join().unwrap();
    for _ in 1..CAPACITY {
        assert!(ex.try_spawn(ready(())).is_ok())
    }
    assert!(ex.try_spawn(ready(())).is_err());
    assert!(ex.try_tick()); // drain the retired task's ticket
    let new = ex.try_spawn(pending()).ok().unwrap();
    while ex.try_tick() {}
    old.abort();
    stale.wake_by_ref();
    assert!(!ex.try_tick());
    new.abort();
    ex.run();
    drop(ex);
    stale.wake();
}

#[test]
fn remote_cancellation_releases_local_future_on_owner() {
    let mut ex = TicketExecutor::new();
    let (tx, rx) = mpsc::channel();
    let marker = Rc::new(());
    let local = marker.clone();
    let handle = ex
        .try_spawn(async move {
            tx.send(()).unwrap();
            pending::<()>().await;
            drop(local);
        })
        .ok()
        .unwrap();
    let killer = thread::spawn(move || {
        rx.recv().unwrap();
        handle.abort()
    });
    ex.run();
    killer.join().unwrap();
    assert_eq!(Rc::strong_count(&marker), 1);
}

#[test]
fn unwind_after_self_wake_reclaims_every_slot() {
    let mut ex = TicketExecutor::new();
    assert!(ex
        .try_spawn(poll_fn(|cx| {
            cx.waker().wake_by_ref();
            panic!("intentional unwind");
        }))
        .is_ok());
    assert!(catch_unwind(AssertUnwindSafe(|| ex.try_tick())).is_err());
    ex.run();
    for _ in 0..CAPACITY {
        assert!(ex.try_spawn(ready(())).is_ok())
    }
    ex.run();
}

#[test]
fn arbitrary_capacity_returns_typed_future_on_saturation() {
    for n in [0, 1, 6, 7, 8, 14, 15, 255, 256, 257, 1025] {
        let mut ex = TicketExecutor::with_capacity(n);
        assert_eq!(ex.capacity(), n);
        for _ in 0..3 {
            for _ in 0..n {
                assert!(ex.try_spawn(ready(())).is_ok());
            }
            assert_eq!(ex.available(), 0);
            let pending = ex.try_spawn_result(ready(123)).err().unwrap();
            assert_eq!(ritsu::LocalExecutor::new().run_until(pending), 123);
            ex.run();
            assert_eq!(ex.available(), n);
        }
    }
}

#[test]
fn busy_first_shard_cannot_starve_a_partial_tail() {
    let mut ex = TicketExecutor::with_capacity(15);
    let order = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut handles = Vec::new();
    for id in 0..15 {
        let trace = order.clone();
        let h = ex
            .try_spawn(poll_fn(move |cx| {
                trace.borrow_mut().push(id);
                cx.waker().wake_by_ref();
                Poll::Pending
            }))
            .ok()
            .unwrap();
        handles.push(h);
    }
    for _ in 0..21 {
        assert!(ex.try_tick());
    }
    for (i, row) in order.borrow().as_chunks::<3>().0.iter().enumerate() {
        assert_eq!(*row, [i, i + 7, 14]);
    }
    for h in handles {
        h.abort();
    }
    ex.run();
    assert_eq!(ex.available(), 15);
}

#[test]
fn remote_wake_reaches_each_slot_past_byte_index_and_reuse() {
    let mut ex = TicketExecutor::with_capacity(513);
    let (tx, rx) = mpsc::channel();
    let mut results = Vec::new();
    for id in 0..ex.capacity() {
        let mut sender = Some(tx.clone());
        let (_, result) = ex
            .try_spawn_result(poll_fn(move |cx| {
                if let Some(tx) = sender.take() {
                    tx.send(cx.waker().clone()).unwrap();
                    Poll::Pending
                } else {
                    Poll::Ready(Rc::new(id))
                }
            }))
            .ok()
            .unwrap();
        results.push(result);
    }
    while ex.try_tick() {}
    let wakes: Vec<_> = rx.try_iter().collect();
    assert_eq!(wakes.len(), ex.capacity());
    thread::scope(|s| {
        for chunk in wakes.chunks(65) {
            s.spawn(move || {
                for w in chunk.iter().rev() {
                    w.wake_by_ref();
                }
            });
        }
        ex.run();
    });
    let observer = ritsu::LocalExecutor::new();
    for (id, result) in results.into_iter().enumerate() {
        assert_eq!(*observer.run_until(result).unwrap(), id);
    }
    let handles: Vec<_> = (0..ex.capacity())
        .map(|_| ex.try_spawn(pending()).ok().unwrap())
        .collect();
    while ex.try_tick() {}
    for w in wakes {
        w.wake();
    }
    assert!(!ex.try_tick());
    for h in handles {
        h.abort();
    }
    ex.run();
    assert_eq!(ex.available(), ex.capacity());
}

#[test]
fn result_closes_after_abort_unwind_or_owner_drop() {
    let mut ex = TicketExecutor::with_capacity(3);
    let (abort, cancelled) = ex.try_spawn_result(pending::<usize>()).ok().unwrap();
    let (_, panicked) = ex
        .try_spawn_result(async {
            panic!("test unwind");
        })
        .ok()
        .unwrap();
    let (_, stopped) = ex.try_spawn_result(pending::<usize>()).ok().unwrap();
    thread::spawn(move || abort.abort()).join().unwrap();
    assert!(ex.try_tick());
    assert!(catch_unwind(AssertUnwindSafe(|| ex.try_tick())).is_err());
    assert_eq!(ex.available(), 2);
    drop(ex);
    let observer = ritsu::LocalExecutor::new();
    assert!(observer.run_until(cancelled).is_err());
    assert!(observer.run_until(panicked).is_err());
    assert!(observer.run_until(stopped).is_err());
}

#[test]
fn aborted_slot_resets_for_reuse_but_escaped_waker_stays_retired() {
    let mut owner = TicketExecutor::with_capacity(1);
    let task = owner.try_spawn(pending()).ok().unwrap();
    task.abort();
    drop(task);
    assert!(owner.try_tick());
    let (tx, rx) = mpsc::channel();
    assert!(owner
        .try_spawn(poll_fn(move |cx| {
            tx.send(cx.waker().clone()).unwrap();
            Poll::Ready(())
        }))
        .is_ok());
    assert!(owner.try_tick());
    let stale = rx.try_recv().unwrap();
    let new = owner.try_spawn(pending()).ok().unwrap();
    assert!(owner.try_tick());
    thread::spawn(move || stale.wake()).join().unwrap();
    assert!(!owner.try_tick());
    new.abort();
    owner.run();
    assert_eq!(owner.available(), 1);
}

#[test]
fn equal_local_tickets_at_block_boundary_keep_distinct_identity_after_shutdown() {
    let mut executor = TicketExecutor::with_capacity(57);
    let (send, recv) = mpsc::channel();
    let mut handles = Vec::new();
    for id in 0..57 {
        let send = send.clone();
        let mut first = true;
        handles.push(
            executor
                .try_spawn(poll_fn(move |cx| {
                    if std::mem::take(&mut first) {
                        if id == 0 || id == 56 {
                            send.send((id, cx.waker().clone())).unwrap();
                        }
                        Poll::Pending
                    } else {
                        send.send((id, cx.waker().clone())).unwrap();
                        Poll::Ready(())
                    }
                }))
                .ok()
                .unwrap(),
        );
    }
    while executor.try_tick() {}
    let (a, first) = recv.try_recv().unwrap();
    let (b, last) = recv.try_recv().unwrap();
    assert_eq!((a, b), (0, 56));
    last.wake_by_ref();
    assert!(executor.try_tick());
    assert_eq!(recv.try_recv().unwrap().0, 56);
    assert!(!executor.try_tick());
    first.wake_by_ref();
    assert!(executor.try_tick());
    assert_eq!(recv.try_recv().unwrap().0, 0);
    assert_eq!(executor.available(), 2);
    drop(executor);
    thread::spawn(move || {
        first.wake();
        last.wake();
        for handle in handles {
            handle.abort();
        }
    })
    .join()
    .unwrap();
    assert!(recv.try_recv().is_err());
}

#[test]
fn every_byte_in_nine_full_shards_gets_service_then_drains_debt() {
    const N: usize = 9 * CAPACITY;
    let mut ex = TicketExecutor::with_capacity(N);
    let polls = Rc::new([const { Cell::new(0) }; N]);
    for slot in 0..N {
        let counts = polls.clone();
        assert!(ex
            .try_spawn(poll_fn(move |cx| {
                let n = counts[slot].get() + 1;
                counts[slot].set(n);
                cx.waker().wake_by_ref();
                if n == 1 {
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }))
            .is_ok());
    }
    for round in 1..=2 {
        for _ in 0..N {
            assert!(ex.try_tick());
        }
        assert!(polls.iter().all(|n| n.get() == round));
        assert_eq!(ex.available(), 0);
    }
    for n in 1..=N {
        assert!(ex.try_tick());
        assert_eq!(ex.available(), n);
    }
    assert!(!ex.try_tick());
    assert!(polls.iter().all(|n| n.get() == 2));
}

#[test]
fn sparse_growth_and_idle_reset_retain_the_highest_quarantined_ticket() {
    let mut ex = TicketExecutor::with_capacity(512);
    for _ in 0..2 {
        let mut handles = Vec::new();
        for _ in 0..56 {
            handles.push(ex.try_spawn(pending()).ok().unwrap());
            assert!(ex.try_tick());
        }
        assert!(ex
            .try_spawn(poll_fn(|cx| {
                cx.waker().wake_by_ref();
                Poll::Ready(())
            }))
            .is_ok());
        assert!(ex.try_tick());
        assert_eq!(ex.available(), 512 - 57);
        for h in handles {
            h.abort();
        }
        ex.run();
        assert_eq!(ex.available(), 512);
        assert!(!ex.try_tick());
    }
}

#[test]
fn post_burst_singleton_rechecks_occupancy_and_quarantine() {
    const N: usize = 513;
    let mut ex = TicketExecutor::with_capacity(N);
    let (tx, rx) = mpsc::channel();
    let mut calls = 0;
    let survivor = ex
        .try_spawn(poll_fn(move |cx| {
            calls += 1;
            if calls == 1 {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Pending
            } else if calls == 2 {
                cx.waker().wake_by_ref();
                Poll::Pending
            } else {
                cx.waker().wake_by_ref();
                Poll::Ready(())
            }
        }))
        .ok()
        .unwrap();
    for _ in 1..N {
        assert!(ex.try_spawn(ready(())).is_ok());
    }
    while ex.try_tick() {}
    assert_eq!(ex.available(), N - 1);
    // Last selected peer is now free, so the low survivor needs a full scan.
    let wake = rx.recv().unwrap();
    wake.wake_by_ref();
    assert!(ex.try_tick());
    // It is now the sole owner. Its final self-wake must still drain.
    assert!(ex.try_tick());
    assert_eq!(ex.available(), N - 1);
    assert!(ex.try_tick());
    assert_eq!(ex.available(), N);
    let next = ex.try_spawn(pending()).ok().unwrap();
    assert!(ex.try_tick());
    survivor.abort();
    wake.wake();
    assert!(!ex.try_tick());
    next.abort();
    ex.run();
    assert_eq!(ex.available(), N);
}

#[test]
fn one_slot_can_recycle_at_a_full_word_behind_stale_signals() {
    let mut ex = TicketExecutor::new();
    let (tx, rx) = mpsc::channel();
    for _ in 0..CAPACITY {
        let tx = tx.clone();
        assert!(ex
            .try_spawn(poll_fn(move |cx| {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Ready(())
            }))
            .is_ok());
    }
    let mut stale = Vec::new();
    for _ in 0..CAPACITY * 3 {
        assert!(ex.try_tick());
        assert_eq!(ex.available(), 1);
        stale.push(rx.recv().unwrap());
        let tx = tx.clone();
        assert!(ex
            .try_spawn(poll_fn(move |cx| {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Ready(())
            }))
            .is_ok());
        for w in &stale {
            w.wake_by_ref();
        }
        assert_eq!(ex.available(), 0);
    }
    ex.run();
    assert_eq!(rx.try_iter().count(), CAPACITY);
    assert_eq!(ex.available(), CAPACITY);
}

#[test]
fn sparse_regions_preserve_order_and_drain_after_unwind() {
    // Fill one partial final block and leave holes spanning full blocks.
    const N: usize = 56 * 8 + 1;
    let mut ex = TicketExecutor::with_capacity(N);
    let (tx, rx) = mpsc::channel();
    let (done, order) = mpsc::channel();
    for id in 0..N {
        if matches!(id, 0 | 55 | 56 | 280) || id == N - 1 {
            let (tx, done) = (tx.clone(), done.clone());
            let mut first = true;
            assert!(ex
                .try_spawn(poll_fn(move |cx| {
                    if std::mem::take(&mut first) {
                        tx.send((id, cx.waker().clone())).unwrap();
                        return Poll::Pending;
                    }
                    done.send(id).unwrap();
                    cx.waker().wake_by_ref();
                    assert_ne!(id, 280, "unwind after wake");
                    Poll::Ready(())
                }))
                .is_ok());
        } else {
            assert!(ex.try_spawn(ready(())).is_ok());
        }
    }
    while ex.try_tick() {}
    assert_eq!(ex.available(), N - 5);
    let mut survivors = rx.try_iter().collect::<Vec<_>>();
    survivors.sort_by_key(|(id, _)| *id);
    for (_, wake) in survivors.iter().rev() {
        wake.wake_by_ref();
    }
    let mut panics = 0;
    loop {
        match catch_unwind(AssertUnwindSafe(|| ex.try_tick())) {
            Ok(false) => break,
            Ok(true) => (),
            Err(_) => panics += 1,
        }
    }
    assert_eq!(panics, 1);
    let mut seen = order.try_iter().collect::<Vec<_>>();
    assert_eq!(seen.len(), 5);
    let offset = seen.iter().position(|&id| id == 0).unwrap();
    seen.rotate_left(offset);
    assert_eq!(seen, [0, 55, 56, 280, N - 1]);
    assert_eq!(ex.available(), N);
    // Replace every occupant. Old wakers cannot revive any retired job.
    for _ in 0..N {
        assert!(ex.try_spawn(ready(())).is_ok());
    }
    for (_, wake) in survivors {
        wake.wake();
    }
    ex.run();
    assert_eq!(ex.available(), N);
}

#[test]
fn delayed_result_callbacks_cannot_poll_a_reused_tail_slot() {
    use std::{
        future::Future,
        pin::Pin,
        task::{Context, Wake},
    };

    // Split callback selection from delivery to the original worker.
    struct Relay(Waker, mpsc::Sender<Waker>);
    impl Wake for Relay {
        fn wake(self: Arc<Self>) {
            self.1.send(self.0.clone()).unwrap();
        }
    }

    // Pin every other slot, including the same byte in eight earlier
    // shards. The next admission must reuse the partial tail.
    const N: usize = 8 * CAPACITY + 1;
    let mut ex = TicketExecutor::with_capacity(N);
    let mut peers = Vec::new();
    for _ in 1..N {
        peers.push(ex.try_spawn(pending()).ok().unwrap());
        assert!(ex.try_tick());
    }

    let (tx, delayed) = mpsc::channel();
    let mut callbacks = Vec::new();
    for generation in 0..2 * CAPACITY {
        let (producer, mut result) = ritsu::oneshot::channel();
        let relay = tx.clone();
        let observer = ex
            .try_spawn(poll_fn(move |cx| {
                let waker = Waker::from(Arc::new(Relay(cx.waker().clone(), relay.clone())));
                let mut other = Context::from_waker(&waker);
                assert!(Pin::new(&mut result).poll(&mut other).is_pending());
                Poll::Pending
            }))
            .ok()
            .unwrap();
        assert!(ex.try_tick());
        if generation % 2 == 0 {
            producer.send(generation).unwrap();
        } else {
            drop(producer);
        }
        callbacks.push(delayed.try_recv().unwrap());
        observer.abort();
        assert!(ex.try_tick());
        assert_eq!(ex.available(), 1);
        assert!(!ex.try_tick());
    }

    let (tx, rx) = mpsc::channel();
    let mut first = true;
    assert!(ex
        .try_spawn(poll_fn(move |cx| {
            if std::mem::take(&mut first) {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        }))
        .is_ok());
    assert!(ex.try_tick());
    let live = rx.try_recv().unwrap();
    thread::spawn(move || {
        for expired in callbacks {
            expired.wake();
        }
    })
    .join()
    .unwrap();
    assert!(!ex.try_tick());
    assert_eq!(ex.available(), 0);

    live.wake();
    assert!(ex.try_tick());
    assert_eq!(ex.available(), 1);
    for peer in peers {
        peer.abort();
    }
    for _ in 1..N {
        assert!(ex.try_tick());
    }
    assert!(!ex.try_tick());
    assert_eq!(ex.available(), N);
}

#[test]
fn shared_turn_survives_merged_aborts_a_self_wake_and_tail_reuse() {
    let mut ex = TicketExecutor::new();
    let (tx, rx) = mpsc::channel();
    let mut polls = 0;
    let source = ritsu::future::shared(poll_fn(move |cx| {
        polls += 1;
        match polls {
            1 => {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Pending
            }
            2 => {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            3 => Poll::Ready(37),
            _ => panic!("completed computation was polled again"),
        }
    }));
    let delivered = Rc::new(Cell::new(0usize));
    let mut handles = Vec::new();
    for id in 0..CAPACITY {
        let observer = source.clone();
        let mask = delivered.clone();
        let task = ex
            .try_spawn(async move {
                assert_eq!(observer.await, 37);
                mask.set(mask.get() | (1 << id));
            })
            .ok()
            .unwrap();
        handles.push(task);
        assert!(ex.try_tick());
    }
    drop(source);
    assert!(!ex.try_tick());
    let relay = rx.try_recv().unwrap();
    relay.wake_by_ref();
    relay.wake_by_ref();
    // Each abort merges with the selected task's pending ticket. The
    // dropped observer must forward its notification to the next one.
    for (id, handle) in handles.iter().take(CAPACITY - 2).enumerate() {
        handle.abort();
        assert!(ex.try_tick());
        assert_eq!(ex.available(), id + 1);
        assert_eq!(delivered.get(), 0);
    }
    // The next driver yields with a self-wake, then publishes once.
    assert!(ex.try_tick());
    assert_eq!(delivered.get(), 0);
    assert!(ex.try_tick());
    assert_eq!(delivered.get(), 1 << (CAPACITY - 2));
    assert!(ex.try_tick());
    assert_eq!(delivered.get(), 3 << (CAPACITY - 2));
    assert_eq!(ex.available(), CAPACITY);

    let next = ex.try_spawn(pending()).ok().unwrap();
    assert!(ex.try_tick());
    relay.wake();
    for retired in handles {
        retired.abort();
    }
    assert!(!ex.try_tick());
    next.abort();
    assert!(ex.try_tick());
    assert_eq!(ex.available(), CAPACITY);
}
