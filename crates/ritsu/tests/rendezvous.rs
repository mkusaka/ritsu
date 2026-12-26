use ritsu::{
    sync::{rendezvous::channel, RecvError, SendError, TryRecvError, TrySendError},
    LocalExecutor,
};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};
fn poll<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn no_buffer_and_oldest_live_sender_wins() {
    let (tx, rx) = channel();
    assert_eq!(tx.try_send(1), Err(TrySendError::Full(1)));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    let mut sends = [1, 2, 3].map(|n| Box::pin(tx.send(n)));
    for send in &mut sends {
        assert!(poll(send.as_mut()).is_pending());
    }
    let [mut a, b, mut c] = sends;
    drop(b);
    assert!(poll(a.as_mut()).is_pending());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(rx.try_recv(), Ok(3));
    assert!(rx.close());
    assert!(!tx.close());
    assert_eq!(poll(c.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(poll(a.as_mut()), Poll::Ready(Ok(())));
}

#[test]
fn paired_receivers_own_deliveries_across_close() {
    let (tx, rx) = channel();
    let mut waits = [(); 4].map(|_| Box::pin(rx.recv()));
    for wait in &mut waits {
        assert!(poll(wait.as_mut()).is_pending());
    }
    let [mut a, b, mut c, mut d] = waits;
    drop(b);
    assert!(poll(a.as_mut()).is_pending());
    assert_eq!(tx.try_send(1), Ok(()));
    assert_eq!(poll(std::pin::pin!(tx.send(2))), Poll::Ready(Ok(())));
    drop(tx);
    assert_eq!(poll(d.as_mut()), Poll::Ready(Err(RecvError)));
    assert_eq!(poll(c.as_mut()), Poll::Ready(Ok(2)));
    assert_eq!(poll(a.as_mut()), Poll::Ready(Ok(1)));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

#[test]
fn unmatched_sender_recovers_payload_on_last_receiver_drop() {
    let (tx, rx) = channel();
    let peer = rx.clone();
    let mut wait = std::pin::pin!(tx.send(11));
    assert!(poll(wait.as_mut()).is_pending());
    drop(rx);
    assert!(!tx.is_closed());
    drop(peer);
    assert!(tx.is_closed());
    assert_eq!(poll(wait.as_mut()), Poll::Ready(Err(SendError(11))));
    assert_eq!(tx.try_send(42), Err(TrySendError::Closed(42)));
}

#[test]
fn cancellation_drops_pending_offer_and_committed_delivery_outside_lock() {
    struct Probe(ritsu::sync::rendezvous::Sender<Probe>);
    impl Drop for Probe {
        fn drop(&mut self) {
            assert!(!self.0.is_closed());
        }
    }
    let (tx, rx) = channel();
    {
        let mut offer = std::pin::pin!(tx.send(Probe(tx.clone())));
        assert!(poll(offer.as_mut()).is_pending());
    }
    {
        let mut wait = std::pin::pin!(rx.recv());
        assert!(poll(wait.as_mut()).is_pending());
        assert!(tx.try_send(Probe(tx.clone())).is_ok());
    }
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn competing_drivers_observe_every_value_exactly_once() {
    let (tx, rx) = channel();
    let count = if cfg!(miri) { 3 } else { 512 };
    std::thread::scope(|scope| {
        for i in 0..2 {
            let tx = tx.clone();
            scope.spawn(move || {
                let ex = LocalExecutor::new();
                for n in 0..count {
                    ex.run_until(tx.send((i, n))).unwrap();
                }
            });
        }
        drop(tx);
        let workers = [(); 2].map(|_| {
            let rx = rx.clone();
            scope.spawn(move || {
                let ex = LocalExecutor::new();
                let mut seen = Vec::new();
                while let Ok(value) = ex.run_until(rx.recv()) {
                    seen.push(value);
                }
                seen
            })
        });
        let mut seen: Vec<_> = workers
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect();
        seen.sort_unstable();
        assert_eq!(
            seen,
            (0..2)
                .flat_map(|i| (0..count).map(move |n| (i, n)))
                .collect::<Vec<_>>()
        );
    });
}
