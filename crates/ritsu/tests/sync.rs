use ritsu::{
    io::timeout,
    sync::{bounded, CancellationToken, Semaphore, TrySendError},
    LocalExecutor,
};
use std::{sync::Arc, time::Duration};
#[test]
fn cancellation_broadcast_survives_listener_drop() {
    let ex = LocalExecutor::new();
    let token = CancellationToken::new();
    let mut listeners = Vec::new();
    for _ in 0..16 {
        let observer = token.clone();
        listeners.push(ex.spawn_local(async move { observer.cancelled().await }));
        assert!(ex.tick());
    }
    drop(listeners.pop());
    assert!(ex.tick());
    let other = token.clone();
    std::thread::spawn(move || assert!(other.cancel()))
        .join()
        .unwrap();
    assert!(!token.cancel());
    ex.run_until(timeout(Duration::from_secs(3), async {
        for waiter in listeners {
            waiter.await.unwrap();
        }
        token.cancelled().await;
    }))
    .unwrap();
}

#[test]
fn bounded_sender_is_resumed_when_capacity_is_released() {
    let ex = LocalExecutor::new();
    let (tx, rx) = bounded(1);
    tx.try_send(1).unwrap();
    assert_eq!(tx.try_send(2), Err(TrySendError::Full(2)));
    let task = ex.spawn_local(async move { tx.send(2).await.unwrap() });
    assert!(ex.tick());
    assert!(!ex.tick());
    assert_eq!(rx.try_recv(), Ok(1));
    assert!(ex.tick());
    ex.run_until(task).unwrap();
    assert_eq!(rx.try_recv(), Ok(2));
    assert!(rx.is_closed());
}

#[test]
fn aborted_holder_releases_permit() {
    let ex = LocalExecutor::new();
    let sem = Arc::new(Semaphore::new(1));
    let inner = sem.clone();
    let holder = ex.spawn_local(async move {
        let _guard = inner.acquire().await;
        std::future::pending::<()>().await;
    });
    assert!(ex.tick());
    assert!(sem.try_acquire().is_none());
    holder.abort();
    assert!(ex.tick());
    assert!(sem.try_acquire().is_some());
}
