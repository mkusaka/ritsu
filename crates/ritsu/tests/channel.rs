use ritsu::{
    channel::oneshot::{channel, Closed},
    time, LocalExecutor,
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
fn dropping_a_waiting_receiver_releases_its_waker_before_send() {
    use std::{
        future::Future,
        pin::Pin,
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct Observer;
    impl Wake for Observer {
        fn wake(self: Arc<Self>) {
            panic!("receiver has gone away");
        }
    }
    let (tx, mut rx) = channel();
    let observer = Arc::new(Observer);
    let waker = Waker::from(observer.clone());
    assert!(Pin::new(&mut rx)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(waker);
    drop(rx);
    assert_eq!(Arc::strong_count(&observer), 1);
    assert_eq!(tx.send(5), Err(5));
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

#[test]
fn an_unbounded_send_is_visible_when_its_wake_closes_the_channel() {
    use ritsu::channel::{mpsc, Sender, TryRecvError};
    use std::{
        future::Future,
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct Close(Sender<u8>);
    impl Wake for Close {
        fn wake(self: Arc<Self>) {
            self.0.close();
        }
    }
    let (tx, mut rx) = mpsc::unbounded();
    let waker = Waker::from(Arc::new(Close(tx.clone())));
    {
        let mut wait = std::pin::pin!(rx.recv());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        tx.try_send(42).unwrap();
    }
    assert!(rx.is_closed());
    assert_eq!(rx.len(), 1);
    assert!(!rx.is_empty());
    assert_eq!(rx.try_recv(), Ok(42));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

#[test]
fn single_owner_endpoints_report_occupancy() {
    let (mut tx, mut rx) = ritsu::channel::spsc::bounded(2);
    assert_eq!((tx.capacity(), rx.capacity()), (Some(2), Some(2)));
    assert!(tx.is_empty() && rx.is_empty());
    tx.try_send(1).unwrap();
    assert_eq!((tx.len(), rx.len()), (1, 1));
    assert!(!tx.is_full());
    tx.try_send(2).unwrap();
    assert!(tx.is_full() && rx.is_full());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(tx.len(), 1);
    let (_tx, rx) = ritsu::channel::mpsc::unbounded::<u8>();
    assert_eq!(rx.capacity(), None);
    assert!(!rx.is_full());
    let (tx, _rx) = ritsu::channel::priority::bounded(1);
    tx.try_send(1, ()).unwrap();
    assert!(tx.is_full());
}

#[test]
fn every_channel_and_service_error_is_a_standard_error() {
    fn check<E: std::error::Error + 'static>(error: E, text: &str) {
        let erased: Box<dyn std::error::Error> = Box::new(error);
        assert_eq!(erased.to_string(), text);
    }
    use ritsu::{
        blocking,
        channel::{self, oneshot},
        files, fs,
    };
    check(oneshot::Closed, "the sender was dropped without sending");
    check(time::Elapsed, "the deadline elapsed");
    check(channel::RecvError, "channel closed");
    check(channel::TryRecvError::Empty, "channel empty or closed");
    check(channel::SendError(1), "channel closed");
    check(channel::TrySendError::Full(1), "channel full or closed");
    check(
        channel::broadcast::TryRecvError::Lagged(2),
        "missed 2 broadcast messages",
    );
    check(
        channel::broadcast::RecvError::Lagged(2),
        "missed 2 broadcast messages",
    );
    check(channel::broadcast::RecvError::Closed, "broadcast closed");
    check(channel::actor::AskError::Closed(1), "actor mailbox closed");
    let pool = blocking::Pool::new(1, 1).unwrap();
    ritsu::LocalExecutor::new().run_until(pool.drain()).unwrap();
    check(
        pool.submit(|| ()).unwrap_err(),
        "the blocking pool is shut down",
    );
    let error = || std::io::Error::other("cause");
    check(
        fs::PositionError {
            error: error(),
            buffer: vec![1],
        },
        "positional operation was not started: cause",
    );
    check(
        files::Rejected {
            error: error(),
            file: std::fs::File::open("Cargo.toml").unwrap(),
            buffer: vec![1],
        },
        "file operation was not accepted: cause",
    );
}

#[test]
fn debug_of_an_error_hides_the_returned_value() {
    use ritsu::{
        channel::{actor::AskError, SendError, TrySendError},
        files, fs,
    };
    assert_eq!(format!("{:?}", SendError("secret")), "SendError { .. }");
    assert_eq!(format!("{:?}", TrySendError::Full("secret")), "Full(..)");
    assert_eq!(
        format!("{:?}", TrySendError::Closed("secret")),
        "Closed(..)"
    );
    assert_eq!(format!("{:?}", AskError::Closed("secret")), "Closed(..)");
    assert_eq!(format!("{:?}", AskError::<()>::Abandoned), "Abandoned");
    let error = || std::io::Error::other("cause");
    let position = fs::PositionError {
        error: error(),
        buffer: "secret",
    };
    let rejected = files::Rejected {
        error: error(),
        file: std::fs::File::open("Cargo.toml").unwrap(),
        buffer: "secret",
    };
    for text in [format!("{position:?}"), format!("{rejected:?}")] {
        assert!(text.contains("cause") && !text.contains("secret"), "{text}");
    }
}

#[cfg(target_has_atomic = "64")]
#[test]
fn the_mailbox_shares_the_channel_error_types() {
    use ritsu::channel::{RecvError, SendError, TryRecvError, TrySendError};
    let ex = ritsu::LocalExecutor::new();
    let (tx, mut rx) = ritsu::internal::mailbox::channel();
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(ex.run_until(tx.send(1)), Ok(()));
    rx.close();
    assert_eq!(ex.run_until(tx.send(2)), Err(SendError(2)));
    assert_eq!(tx.try_send(3), Err(TrySendError::Closed(3)));
    assert_eq!(ex.run_until(rx.recv()), Ok(1));
    assert_eq!(ex.run_until(rx.recv()), Err(RecvError));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

#[test]
fn premise_last_receiver_closes_before_dropping_a_blocked_payload() {
    use ritsu::channel::{bounded, TrySendError};
    use std::{sync::mpsc, thread, time::Duration};

    const LIMIT: Duration = Duration::from_secs(5);
    struct Payload(Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>);
    impl Drop for Payload {
        fn drop(&mut self) {
            if let Some((enter, gate)) = self.0.take() {
                enter.send(()).unwrap();
                let _ = gate.recv_timeout(2 * LIMIT);
            }
        }
    }

    let (tx, rx) = bounded(1);
    let (enter, entered) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    assert!(tx.try_send(Payload(Some((enter, gate)))).is_ok());
    let retire = thread::spawn(move || drop(rx));
    entered.recv_timeout(LIMIT).unwrap();
    let (checked, result) = mpsc::channel();
    let send = thread::spawn(move || {
        let _ = checked.send(matches!(
            tx.try_send(Payload(None)),
            Err(TrySendError::Closed(_))
        ));
    });
    let closed = result.recv_timeout(LIMIT);
    drop(release);
    retire.join().unwrap();
    send.join().unwrap();
    assert_eq!(closed, Ok(true));
}

#[test]
fn detached_channel_values_have_independent_unwind_scopes() {
    use ritsu::channel::{bounded, broadcast, priority};
    use std::{cell::RefCell, panic::AssertUnwindSafe};

    struct Fault<'a>(&'a RefCell<Vec<(usize, bool)>>, usize);
    impl Drop for Fault<'_> {
        fn drop(&mut self) {
            let active = std::thread::panicking();
            self.0.borrow_mut().push((self.1, active));
            // Record a nested drop without aborting an unpatched test binary.
            if !active {
                std::panic::panic_any(self.1);
            }
        }
    }

    let cases = 4 + usize::from(cfg!(target_has_atomic = "64"));
    for case in 0..cases {
        let seen = RefCell::new(Vec::new());
        let first = std::panic::catch_unwind(AssertUnwindSafe(|| match case {
            0 => {
                let (tx, rx) = bounded(2);
                assert!(tx.try_send(Fault(&seen, 1)).is_ok());
                assert!(tx.try_send(Fault(&seen, 2)).is_ok());
                tx.close();
                drop(rx);
            }
            1 => {
                let (tx, rx) = priority::bounded(2);
                assert!(tx.try_send(7, Fault(&seen, 1)).is_ok());
                assert!(tx.try_send(7, Fault(&seen, 2)).is_ok());
                drop(rx);
            }
            #[cfg(target_has_atomic = "64")]
            4 => {
                let (tx, rx) = ritsu::internal::mailbox::channel();
                assert!(tx.try_send(Fault(&seen, 1)).is_ok());
                assert!(tx.try_send(Fault(&seen, 2)).is_ok());
                drop(rx);
            }
            _ => {
                let (tx, rx) = broadcast::channel(2);
                assert!(tx.send(Fault(&seen, 1)).is_ok());
                assert!(tx.send(Fault(&seen, 2)).is_ok());
                // A new subscriber starts after the buffered prefix.
                let _later = (case == 3).then(|| tx.subscribe());
                drop(rx);
            }
        }))
        .unwrap_err();
        assert_eq!(first.downcast_ref::<usize>(), Some(&1));
        assert_eq!(seen.into_inner(), [(1, false), (2, false)]);
    }
}

#[test]
fn withdrawing_an_offer_does_not_unwind_through_its_payload() {
    use ritsu::channel::{bounded, rendezvous};
    use std::{
        cell::Cell,
        future::Future,
        panic::AssertUnwindSafe,
        sync::Arc,
        task::{Context, Wake, Waker},
    };

    struct Observer;
    impl Wake for Observer {
        fn wake(self: Arc<Self>) {
            drop(self);
        }
    }
    impl Drop for Observer {
        fn drop(&mut self) {
            panic!("retired observer")
        }
    }
    struct Payload<'a>(Option<&'a Cell<Option<bool>>>);
    impl Drop for Payload<'_> {
        fn drop(&mut self) {
            if let Some(seen) = self.0 {
                let active = std::thread::panicking();
                seen.set(Some(active));
                if !active {
                    panic!("discarded value");
                }
            }
        }
    }
    fn withdraw(future: impl Future) {
        let mut send = Box::pin(future);
        let waker = Waker::from(Arc::new(Observer));
        let mut cx = Context::from_waker(&waker);
        assert!(send.as_mut().poll(&mut cx).is_pending());
        drop(waker);
        let fault = std::panic::catch_unwind(AssertUnwindSafe(|| drop(send))).unwrap_err();
        assert_eq!(fault.downcast_ref::<&str>(), Some(&"retired observer"));
    }

    let seen = Cell::new(None);
    let (tx, _rx) = bounded(1);
    assert!(tx.try_send(Payload(None)).is_ok());
    withdraw(tx.send(Payload(Some(&seen))));
    assert_eq!(seen.take(), Some(false));
    let (sender, _receiver) = rendezvous::channel();
    withdraw(sender.send(Payload(Some(&seen))));
    assert_eq!(seen.take(), Some(false));

    let (priorities, _consumer) = ritsu::channel::priority::bounded(1);
    assert!(priorities.try_send(0, Payload(None)).is_ok());
    withdraw(priorities.send(1, Payload(Some(&seen))));
    assert_eq!(seen.take(), Some(false));

    #[cfg(target_has_atomic = "64")]
    {
        let (mail, _inbox) = ritsu::internal::mailbox::channel();
        for _ in 0..ritsu::internal::mailbox::CAPACITY {
            assert!(mail.try_send(Payload(None)).is_ok());
        }
        withdraw(mail.send(Payload(Some(&seen))));
        assert_eq!(seen.take(), Some(false));
    }
}
