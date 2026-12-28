use ritsu::{
    channel::{rendezvous::channel, RecvError, SendError, TryRecvError},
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
fn poll<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn no_buffer_and_oldest_live_sender_wins() {
    let (tx, rx) = channel();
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
fn waiting_receivers_take_offers_in_order_and_close_fails_the_rest() {
    let (tx, rx) = channel();
    let mut waits = [(); 4].map(|_| Box::pin(rx.recv()));
    for wait in &mut waits {
        assert!(poll(wait.as_mut()).is_pending());
    }
    let [mut a, b, mut c, mut d] = waits;
    drop(b);
    assert!(poll(a.as_mut()).is_pending());
    let mut first = std::pin::pin!(tx.send(1));
    let mut second = std::pin::pin!(tx.send(2));
    let mut last = std::pin::pin!(tx.send(3));
    assert!(poll(first.as_mut()).is_pending());
    assert!(poll(second.as_mut()).is_pending());
    // Not selected, so it does not overtake.
    assert!(poll(d.as_mut()).is_pending());
    assert_eq!(poll(a.as_mut()), Poll::Ready(Ok(1)));
    assert_eq!(poll(c.as_mut()), Poll::Ready(Ok(2)));
    assert!(poll(last.as_mut()).is_pending());
    assert!(rx.close());
    assert_eq!(poll(d.as_mut()), Poll::Ready(Err(RecvError)));
    assert_eq!(poll(last.as_mut()), Poll::Ready(Err(SendError(3))));
    // Values taken before the close count as sent.
    assert_eq!(poll(second.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(poll(first.as_mut()), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

#[test]
fn dropping_a_selected_receive_leaves_the_value_with_its_sender() {
    let (tx, rx) = channel();
    let mut cancelled = Box::pin(rx.recv());
    let mut peer = std::pin::pin!(rx.recv());
    assert!(poll(cancelled.as_mut()).is_pending());
    let count = std::sync::Arc::new(Count::default());
    let waker = Waker::from(count.clone());
    assert!(peer
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    let mut send = std::pin::pin!(tx.send(5));
    assert!(poll(send.as_mut()).is_pending());
    assert_eq!(count.0.load(std::sync::atomic::Ordering::Relaxed), 0);
    drop(cancelled);
    // The other receiver is told and gets the value.
    assert_eq!(count.0.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(poll(send.as_mut()).is_pending());
    assert_eq!(poll(peer.as_mut()), Poll::Ready(Ok(5)));
    assert_eq!(poll(send.as_mut()), Poll::Ready(Ok(())));

    // With no other receiver the sender keeps waiting.
    let mut cancelled = Box::pin(rx.recv());
    assert!(poll(cancelled.as_mut()).is_pending());
    let mut send = std::pin::pin!(tx.send(6));
    assert!(poll(send.as_mut()).is_pending());
    drop(cancelled);
    assert!(poll(send.as_mut()).is_pending());
    assert_eq!(rx.try_recv(), Ok(6));
    assert_eq!(poll(send.as_mut()), Poll::Ready(Ok(())));
}

#[derive(Default)]
struct Count(std::sync::atomic::AtomicUsize);
impl std::task::Wake for Count {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[test]
fn a_receive_cancelled_by_a_timeout_loses_nothing() {
    use std::time::Duration;
    let (tx, rx) = channel();
    let count: usize = if cfg!(miri) { 3 } else { 300 };
    let seen = std::thread::scope(|scope| {
        scope.spawn(move || {
            let ex = LocalExecutor::new();
            for n in 0..count {
                ex.run_until(tx.send(n)).unwrap();
            }
        });
        let ex = LocalExecutor::new();
        let mut seen = Vec::new();
        loop {
            match ex.run_until(ritsu::time::timeout(Duration::from_micros(5), rx.recv())) {
                Ok(Ok(value)) => seen.push(value),
                Ok(Err(RecvError)) => break seen,
                Err(_) => {}
            }
        }
    });
    assert_eq!(seen, (0..count).collect::<Vec<_>>());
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
    assert_eq!(
        poll(std::pin::pin!(tx.send(42))),
        Poll::Ready(Err(SendError(42)))
    );
}

#[test]
fn cancellation_drops_a_pending_offer_outside_the_lock() {
    struct Probe(ritsu::channel::rendezvous::Sender<Probe>);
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

/// A receiver that goes away wakes the next one only if it leaves an offer to it.
#[test]
fn a_dropped_receive_wakes_nobody_for_nothing() {
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let (tx, rx) = channel();
    let woken = [(); 4].map(|_| Arc::new(Count(AtomicUsize::new(0))));
    let mut waits = [(); 4].map(|_| Box::pin(rx.recv()));
    for (wait, count) in waits.iter_mut().zip(&woken) {
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
    }
    let counts = || {
        woken
            .each_ref()
            .map(|count| count.0.load(Ordering::Relaxed))
    };
    let [first, second, third, _last] = waits;

    let mut send = Box::pin(tx.send(1));
    assert!(poll(send.as_mut()).is_pending());
    assert_eq!(counts(), [1, 0, 0, 0]);
    // The offer belongs to the first one.
    drop(second);
    assert_eq!(counts(), [1, 0, 0, 0]);
    drop(first);
    assert_eq!(counts(), [1, 0, 1, 0]);
    // Woken, but the offer is gone.
    drop(send);
    drop(third);
    assert_eq!(counts(), [1, 0, 1, 0]);
}
