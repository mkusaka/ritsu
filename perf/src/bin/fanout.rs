//! Same-thread transactions over an immutable Arc snapshot.
//! Only immediate completion and directly-polled wake paths are measured.
use ritsu::{
    channel::{broadcast, priority, watch},
    sync::{Condvar, Mutex, OnceCell, Phaser, VersionedEvent},
};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    hint::black_box,
    sync::Arc,
    task::{Context, Poll, Waker},
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const COUNT: usize = 16_384;

macro_rules! sample {
    ($round:expr,$case:literal,$engine:literal,$index:ident,$body:block) => {{
        let region=Region::new(GLOBAL);
        let start=Instant::now();
        for $index in 0..COUNT $body
        let elapsed=start.elapsed().as_nanos();
        let stats=region.change();
        println!("{},{},{},{},{},{},{}",$case,$engine,$round,COUNT,elapsed,stats.allocations,stats.bytes_allocated);
    }};
}

macro_rules! ready {
    ($future:expr,$cx:expr) => {{
        let Poll::Ready(value) = std::pin::pin!($future).poll($cx) else {
            panic!("unexpected suspension")
        };
        value
    }};
}

macro_rules! init {
    ($round:expr,$engine:literal,$new:expr,$cx:expr) => {{
        sample!($round, "once_cold", $engine, i, {
            let cell = $new;
            assert_eq!(*ready!(cell.get_or_init(|| async { black_box(i) }), $cx), i);
        });
        let cell = $new;
        assert_eq!(*ready!(cell.get_or_init(|| async { 7usize }), $cx), 7);
        sample!($round, "once_ready", $engine, _i, {
            let value = ready!(black_box(&cell).get_or_init(|| async { 8usize }), $cx);
            assert_eq!(*value, 7);
        });
    }};
}

fn native(round: usize, cx: &mut Context<'_>) {
    init!(round, "ritsu", OnceCell::new(), cx);
    sample!(round, "watch_cold", "ritsu", i, {
        let (tx, mut rx) = watch::channel(0usize);
        assert_eq!(tx.send(i).unwrap(), 1);
        assert_eq!(*ready!(rx.changed(), cx).unwrap(), i);
    });
    sample!(round, "broadcast_cold", "ritsu", i, {
        let (tx, mut rx) = broadcast::channel(1);
        assert_eq!(tx.send(i).unwrap(), 1);
        assert_eq!(*rx.try_recv().unwrap().unwrap(), i);
    });
    sample!(round, "revision_cold", "ritsu", _i, {
        let tx = VersionedEvent::new();
        let mut rx = tx.subscribe();
        assert_eq!(tx.notify(), Some(1));
        assert_eq!(ready!(rx.changed(), cx), Some(1));
    });
    sample!(round, "priority_cold", "ritsu", i, {
        let (tx, rx) = priority::bounded(1);
        tx.try_send(0, i).unwrap();
        assert_eq!(rx.try_recv(), Ok((0, i)));
    });
    sample!(round, "phase_cold", "ritsu", _i, {
        let phase = Phaser::new();
        let mut party = phase.register().unwrap();
        assert_eq!(ready!(party.arrive_and_wait(), cx), Some(1));
    });
    let (tx, mut rx) = watch::channel(0usize);
    sample!(round, "watch", "ritsu", i, {
        let mut wait = std::pin::pin!(rx.changed());
        assert!(wait.as_mut().poll(cx).is_pending());
        assert_eq!(tx.send(i).unwrap(), 1);
        let Poll::Ready(Some(snapshot)) = wait.as_mut().poll(cx) else {
            panic!()
        };
        assert_eq!(*snapshot, i);
    });
    let (tx, mut rx) = broadcast::channel(64);
    let mut peer = rx.clone();
    sample!(round, "broadcast2", "ritsu", i, {
        assert_eq!(tx.send(i).unwrap(), 2);
        let a = rx.try_recv().unwrap().unwrap();
        let b = peer.try_recv().unwrap().unwrap();
        assert_eq!(*a, i);
        assert!(Arc::ptr_eq(&a, &b));
    });
    let lock = Mutex::new(0);
    let cv = Condvar::new();
    sample!(round, "condition", "ritsu", i, {
        let mut wait = std::pin::pin!(cv.wait(lock.try_lock().unwrap()));
        assert!(wait.as_mut().poll(cx).is_pending());
        *lock.try_lock().unwrap() = i;
        assert!(cv.notify_one());
        let Poll::Ready(guard) = wait.as_mut().poll(cx) else {
            panic!()
        };
        assert_eq!(*guard, i);
    });
}

fn reference(round: usize, cx: &mut Context<'_>) {
    init!(round, "tokio", tokio::sync::OnceCell::new(), cx);
    sample!(round, "watch_cold", "tokio", i, {
        let (tx, mut rx) = tokio::sync::watch::channel(Arc::new(0usize));
        tx.send(Arc::new(i)).unwrap();
        ready!(rx.changed(), cx).unwrap();
        let snapshot = rx.borrow().clone();
        assert_eq!(*snapshot, i);
    });
    sample!(round, "broadcast_cold", "tokio", i, {
        let (tx, mut rx) = tokio::sync::broadcast::channel(1);
        assert_eq!(tx.send(Arc::new(i)).unwrap(), 1);
        assert_eq!(*rx.try_recv().unwrap(), i);
    });
    let (tx, mut rx) = tokio::sync::watch::channel(Arc::new(0usize));
    sample!(round, "watch", "tokio", i, {
        {
            let mut wait = std::pin::pin!(rx.changed());
            assert!(wait.as_mut().poll(cx).is_pending());
            tx.send(Arc::new(i)).unwrap();
            assert!(matches!(wait.as_mut().poll(cx), Poll::Ready(Ok(()))));
        }
        let snapshot = rx.borrow().clone();
        assert_eq!(*snapshot, i);
    });
    let (tx, mut rx) = tokio::sync::broadcast::channel(64);
    let mut peer = tx.subscribe();
    sample!(round, "broadcast2", "tokio", i, {
        assert_eq!(tx.send(Arc::new(i)).unwrap(), 2);
        let a = rx.try_recv().unwrap();
        let b = peer.try_recv().unwrap();
        assert_eq!(*a, i);
        assert!(Arc::ptr_eq(&a, &b));
    });
}

fn main() {
    println!("case,engine,round,iterations,elapsed_ns,allocations,bytes");
    let cx = &mut Context::from_waker(Waker::noop());
    for round in 0..=12 {
        if round % 2 == 0 {
            native(round, cx);
            reference(round, cx);
        } else {
            reference(round, cx);
            native(round, cx);
        }
    }
}
