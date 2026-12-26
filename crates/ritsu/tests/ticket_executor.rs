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
