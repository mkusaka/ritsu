use ritsu::{
    oneshot::{channel, Closed},
    LocalExecutor,
};

#[test]
fn remote_send_after_registration() {
    let ex = LocalExecutor::new();
    let (tx, rx) = channel();
    let task = ex.spawn_local(rx);
    assert!(ex.tick());
    std::thread::spawn(move || tx.send(42))
        .join()
        .unwrap()
        .unwrap();
    assert!(ex.tick());
    assert_eq!(ex.run_until(task), Ok(Ok(42)));
}

#[test]
fn abandoned_sender_wakes_task() {
    let ex = LocalExecutor::new();
    let (tx, rx) = channel::<()>();
    let task = ex.spawn_local(rx);
    assert!(ex.tick());
    drop(tx);
    assert!(ex.tick());
    assert_eq!(ex.run_until(task), Ok(Err(Closed)));
}

#[test]
fn receiver_drop_returns_payload() {
    let (tx, rx) = channel();
    drop(rx);
    assert_eq!(tx.send(5), Err(5));
}

#[test]
fn early_send_needs_no_wake() {
    let (tx, rx) = channel();
    tx.send(42).unwrap();
    assert_eq!(LocalExecutor::new().run_until(rx), Ok(42));
}

#[test]
fn sender_callback_can_finish_after_a_repoll_and_receiver_drop() {
    use std::{
        future::Future,
        sync::{Arc, Barrier},
        task::{Context, Poll, Wake, Waker},
    };
    struct Delayed(Barrier, Barrier);
    impl Wake for Delayed {
        fn wake(self: Arc<Self>) {
            self.0.wait();
            self.1.wait();
        }
    }
    let (tx, rx) = channel();
    let mut rx = Box::pin(rx);
    let gate = Arc::new(Delayed(Barrier::new(2), Barrier::new(2)));
    let first = Waker::from(gate.clone());
    assert!(rx
        .as_mut()
        .poll(&mut Context::from_waker(&first))
        .is_pending());
    let worker = std::thread::spawn(move || tx.send(42));
    gate.0.wait();
    let result = rx.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    drop(rx);
    gate.1.wait();
    assert_eq!(worker.join().unwrap(), Ok(()));
    assert_eq!(result, Poll::Ready(Ok(42)));
    assert_eq!(Arc::strong_count(&gate), 2);
}

#[test]
fn hostile_waker_does_not_escape_publication_or_abandonment_during_unwind() {
    use std::{
        future::Future,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
    };
    struct Hostile;
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            panic!("notification failed");
        }
    }
    let waker = Waker::from(Arc::new(Hostile));
    let cx = &mut Context::from_waker(&waker);
    let (tx, rx) = channel();
    let mut rx = std::pin::pin!(rx);
    assert!(rx.as_mut().poll(cx).is_pending());
    assert_eq!(tx.send(31), Ok(()));
    assert_eq!(rx.as_mut().poll(cx), Poll::Ready(Ok(31)));
    assert_eq!(rx.as_mut().poll(cx), Poll::Ready(Err(Closed)));
    let (tx, rx) = channel::<()>();
    let mut rx = std::pin::pin!(rx);
    assert!(rx.as_mut().poll(cx).is_pending());
    let err = std::panic::catch_unwind(move || {
        let _sender = tx;
        panic!("outer");
    })
    .unwrap_err();
    assert_eq!(err.downcast_ref::<&str>(), Some(&"outer"));
    assert_eq!(rx.as_mut().poll(cx), Poll::Ready(Err(Closed)));
}
