#![cfg(target_has_atomic = "64")]
use ritsu::{
    internal::mailbox::{channel, RecvError, SendError, TrySendError, CAPACITY},
    LocalExecutor,
};
use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Flag(AtomicBool);
impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed)
    }
}

#[test]
fn cancellation_does_not_strand_another_sender() {
    let (tx, mut rx) = channel();
    let empty = rx.try_recv().unwrap_err();
    assert!(empty.is_empty() && !empty.is_closed());
    for n in 0..CAPACITY {
        tx.try_send(n).unwrap()
    }
    assert_eq!(tx.try_send(77), Err(TrySendError::Full(77)));
    let full = tx.try_send(78).unwrap_err();
    assert!(full.is_full() && !full.is_closed());
    assert_eq!(full.into_inner(), 78);
    let flag = Arc::new(Flag::default());
    let waker = Waker::from(flag.clone());
    let mut cx = Context::from_waker(&waker);
    let mut a = Box::pin(tx.send(77));
    let mut b = Box::pin(tx.send(88));
    assert!(a.as_mut().poll(&mut cx).is_pending());
    assert!(b.as_mut().poll(&mut cx).is_pending());
    assert_eq!(rx.try_recv(), Ok(0));
    drop(a);
    assert!(flag.0.load(Ordering::Relaxed));
    assert_eq!(LocalExecutor::new().run_until(b), Ok(()));
    assert!(rx.close());
    assert!(!rx.close());
    assert_eq!(tx.try_send(9), Err(TrySendError::Closed(9)));
    LocalExecutor::new().run_until(async {
        for n in 1..CAPACITY {
            assert_eq!(rx.recv().await, Ok(n));
        }
        assert_eq!(rx.recv().await, Ok(88));
        assert_eq!(rx.recv().await, Err(RecvError));
        let drained = rx.try_recv().unwrap_err();
        assert!(drained.is_closed() && !drained.is_empty());
        assert!(tx.try_send(10).unwrap_err().is_closed());
    });
}

#[test]
fn receiver_drop_reclaims_buffer_and_wakes_blocked_sender() {
    let (tx, rx) = channel();
    let value = Arc::new(());
    for _ in 0..CAPACITY {
        tx.try_send(value.clone()).unwrap()
    }
    let flag = Arc::new(Flag::default());
    let waker = Waker::from(flag.clone());
    let mut send = Box::pin(tx.send(value.clone()));
    assert!(send
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(rx);
    assert!(flag.0.load(Ordering::Relaxed));
    assert_eq!(Arc::strong_count(&value), 2);
    let SendError(returned) = LocalExecutor::new().run_until(send).unwrap_err();
    assert!(Arc::ptr_eq(&value, &returned));
}

#[test]
fn cancelled_receive_leaves_next_item_for_successor() {
    let (tx, mut rx) = channel();
    let mut recv = Box::pin(rx.recv());
    assert!(recv
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    tx.try_send(String::from("value")).unwrap();
    drop(recv);
    assert_eq!(rx.try_recv().unwrap(), "value");
}

#[test]
fn concurrent_producers_preserve_order_and_last_drop_closes() {
    const COUNT: usize = if cfg!(miri) { 4 } else { 256 };
    let (tx, mut rx) = channel();
    std::thread::scope(|scope| {
        for id in 0..4 {
            let tx = tx.clone();
            scope.spawn(move || {
                LocalExecutor::new().run_until(async move {
                    for n in 0..COUNT {
                        tx.send((id, n)).await.unwrap();
                    }
                })
            });
        }
        drop(tx);
        LocalExecutor::new().run_until(async {
            let mut next = [0; 4];
            while let Ok((id, n)) = rx.recv().await {
                assert_eq!(n, next[id]);
                next[id] += 1;
            }
            assert_eq!(next, [COUNT; 4]);
        });
    });
}

struct Panic;
impl Wake for Panic {
    fn wake(self: Arc<Self>) {
        panic!("mailbox observer");
    }
}

#[test]
fn committed_receive_survives_a_panicking_sender_wake() {
    let (tx, mut rx) = channel();
    for i in 0..CAPACITY {
        tx.try_send(i).unwrap();
    }
    let waker = Waker::from(Arc::new(Panic));
    let mut blocked = std::pin::pin!(tx.send(CAPACITY));
    assert!(blocked
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    assert_eq!(rx.try_recv(), Ok(0));
    assert!(blocked
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_ready());
    assert!(rx.close());
    for i in 1..=CAPACITY {
        assert_eq!(rx.try_recv(), Ok(i));
    }
}

#[test]
fn receiver_drop_reclaims_every_slot_despite_a_panicking_sender_wake() {
    let (tx, rx) = channel();
    let value = Arc::new(());
    for _ in 0..CAPACITY {
        tx.try_send(value.clone()).unwrap();
    }
    let waker = Waker::from(Arc::new(Panic));
    let mut blocked = std::pin::pin!(tx.send(value.clone()));
    assert!(blocked
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(rx);
    assert_eq!(Arc::strong_count(&value), 2);
    let SendError(returned) = LocalExecutor::new().run_until(blocked).unwrap_err();
    assert!(Arc::ptr_eq(&returned, &value));
}

#[test]
fn receiver_wake_cannot_mask_commit_or_last_close() {
    let (tx, mut rx) = channel();
    let waker = Waker::from(Arc::new(Panic));
    let mut cx = Context::from_waker(&waker);
    {
        let mut recv = std::pin::pin!(rx.recv());
        assert!(recv.as_mut().poll(&mut cx).is_pending());
        tx.try_send(41).unwrap();
        assert_eq!(recv.as_mut().poll(&mut cx), std::task::Poll::Ready(Ok(41)));
    }
    let mut recv = std::pin::pin!(rx.recv());
    assert!(recv.as_mut().poll(&mut cx).is_pending());
    drop(tx);
    assert_eq!(
        recv.as_mut().poll(&mut cx),
        std::task::Poll::Ready(Err(RecvError))
    );
}

#[derive(Default)]
struct Probe {
    called: AtomicBool,
    spent: AtomicBool,
}
impl Wake for Probe {
    fn wake(self: Arc<Self>) {
        let mut cx = Context::from_waker(Waker::noop());
        let mut checkpoint = std::pin::pin!(ritsu::coop::checkpoint());
        if checkpoint.as_mut().poll(&mut cx).is_ready() {
            self.spent.store(true, Ordering::Relaxed);
        }
        self.called.store(true, Ordering::Relaxed);
    }
}

#[test]
fn committed_send_spends_its_last_unit_before_waking_a_receiver() {
    let (tx, mut rx) = channel();
    let probe = Arc::new(Probe::default());
    let waker = Waker::from(probe.clone());
    let mut cx = Context::from_waker(&waker);
    let mut recv = std::pin::pin!(rx.recv());
    assert!(recv.as_mut().poll(&mut cx).is_pending());
    LocalExecutor::new().run_until(async {
        for _ in 1..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::checkpoint().await;
        }
        tx.send(7).await.unwrap();
        assert!(probe.called.load(Ordering::Relaxed));
        assert!(!probe.spent.load(Ordering::Relaxed));
    });
    assert_eq!(recv.as_mut().poll(&mut cx), std::task::Poll::Ready(Ok(7)));
}

#[test]
fn detached_values_can_reenter_through_the_last_producers() {
    use std::sync::atomic::AtomicUsize;

    struct Offer {
        producer: Option<ritsu::internal::mailbox::Sender<Offer>>,
        slot: usize,
        seen: Arc<AtomicUsize>,
    }
    impl Drop for Offer {
        fn drop(&mut self) {
            let Some(producer) = self.producer.take() else {
                return;
            };
            let late = Offer {
                producer: None,
                slot: self.slot,
                seen: self.seen.clone(),
            };
            let Err(TrySendError::Closed(back)) = producer.try_send(late) else {
                panic!("a detached value must observe closure");
            };
            assert_eq!(back.slot, self.slot);
            assert!(Arc::ptr_eq(&back.seen, &self.seen));
            let bit = 1 << self.slot;
            assert_eq!(self.seen.fetch_or(bit, Ordering::Relaxed) & bit, 0);
        }
    }

    for preclose in [false, true] {
        let (tx, rx) = channel();
        let seen = Arc::new(AtomicUsize::new(0));
        for slot in 0..CAPACITY {
            let offer = Offer {
                producer: Some(tx.clone()),
                slot,
                seen: seen.clone(),
            };
            assert!(tx.try_send(offer).is_ok());
        }
        if preclose {
            assert!(rx.close());
        }
        // All surviving producer handles are inside the retired array.
        drop(tx);
        drop(rx);
        assert_eq!(seen.load(Ordering::Relaxed), (1 << CAPACITY) - 1);
        assert_eq!(Arc::strong_count(&seen), 1);
    }
}

#[test]
fn committed_receive_spends_its_last_unit_before_waking_a_sender() {
    let (tx, mut rx) = channel();
    for item in 0..CAPACITY {
        tx.try_send(item).unwrap();
    }
    let probe = Arc::new(Probe::default());
    let waker = Waker::from(probe.clone());
    let mut cx = Context::from_waker(&waker);
    let mut send = std::pin::pin!(tx.send(CAPACITY));
    assert!(send.as_mut().poll(&mut cx).is_pending());
    LocalExecutor::new().run_until(async {
        for _ in 1..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::checkpoint().await;
        }
        assert_eq!(rx.recv().await, Ok(0));
        assert!(probe.called.load(Ordering::Relaxed));
        assert!(!probe.spent.load(Ordering::Relaxed));
    });
    assert_eq!(send.as_mut().poll(&mut cx), std::task::Poll::Ready(Ok(())));
    for item in 1..=CAPACITY {
        assert_eq!(rx.try_recv(), Ok(item));
    }
}
