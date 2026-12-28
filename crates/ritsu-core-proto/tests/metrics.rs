#![cfg(feature = "counters")]
use ritsu_core_proto::runtime::{counts, Builder};
use std::{
    future::{poll_fn, Future},
    sync::mpsc,
    task::Poll,
    time::{Duration, Instant},
};
const LIMIT: Duration = Duration::from_secs(20);
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < LIMIT);
        std::thread::yield_now();
    }
}
#[test]
fn holders_and_waiters() {
    let _serial = SERIAL.lock().unwrap();
    let runtime = Builder::new(2).limit(1).build().unwrap();
    let spawner = runtime.spawner();
    let _holder = runtime.spawn(std::future::pending::<()>());
    let mut outside = std::pin::pin!(spawner.spawn_wait(async {}));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(outside.as_mut().poll(&mut cx).is_pending());
    let sample = spawner.metrics();
    assert_eq!((sample.waiting, sample.waits), (1, 1));
    assert!(!sample.all_waiting);
    runtime.shutdown(LIMIT).unwrap();
    assert_eq!(spawner.metrics().waiting, 0);
    assert!(outside.as_mut().poll(&mut cx).is_ready());
}
#[test]
fn deadlock_and_cancellation() {
    let _serial = SERIAL.lock().unwrap();
    let runtime = Builder::new(1).limit(1).build().unwrap();
    let s = runtime.spawner();
    let other = s.clone();
    let (tx, rx) = mpsc::channel();
    let holder = runtime.spawn(async move {
        let mut child = std::pin::pin!(other.spawn_wait(async {}));
        let mut tx = Some(tx);
        poll_fn(|cx| {
            assert!(child.as_mut().poll(cx).is_pending());
            if let Some(tx) = tx.take() {
                tx.send(()).unwrap();
            }
            Poll::<()>::Pending
        })
        .await
    });
    rx.recv_timeout(LIMIT).unwrap();
    let sample = s.metrics();
    assert_eq!((sample.waiting, sample.waits), (1, 1));
    assert!(sample.all_waiting);
    drop(holder);
    until(|| s.metrics().waiting == 0);
    assert!(!s.metrics().all_waiting);
    assert_eq!(s.metrics().waits, 1);
    runtime.shutdown(LIMIT).unwrap();
    assert_eq!(s.metrics().waiting, 0);
}
#[test]
fn queues_and_turns() {
    let _serial = SERIAL.lock().unwrap();
    let before = counts();
    let runtime = Builder::new(1).build().unwrap();
    let s = runtime.spawner();
    let (tx, rx) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    runtime
        .spawn(async move {
            tx.send(()).unwrap();
            wait.recv_timeout(LIMIT).unwrap();
        })
        .detach();
    rx.recv_timeout(LIMIT).unwrap();
    for _ in 0..3 {
        runtime.spawn(async {}).detach();
    }
    let sample = s.metrics();
    assert_eq!((sample.shortest, sample.longest), (3, 3));
    go.send(()).unwrap();
    let (tx, rx) = mpsc::channel();
    runtime
        .spawn(async move {
            let mut left = 20000;
            poll_fn(|cx| {
                if left == 0 {
                    return Poll::Ready(());
                }
                left -= 1;
                cx.waker().wake_by_ref();
                Poll::Pending
            })
            .await;
            tx.send(()).unwrap();
        })
        .detach();
    rx.recv_timeout(LIMIT).unwrap();
    #[cfg(feature = "metric-times")]
    assert!(!ritsu_core_proto::metrics::turns().is_empty());
    runtime.shutdown(LIMIT).unwrap();
    let mut totals = counts();
    for ((_, total), (_, old)) in totals.iter_mut().zip(before) {
        *total = total.wrapping_sub(old);
    }
    let total = |prefix: &str| {
        totals
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .map(|(_, n)| n)
            .sum::<u64>()
    };
    assert_eq!(total("polls"), 20005);
    #[cfg(feature = "metric-times")]
    {
        assert!(total("awake_ns") > 0);
        assert!(total("runnable_us_") > 0);
        assert_eq!(total("runnable_us_"), total("poll_us_"));
    }
}
