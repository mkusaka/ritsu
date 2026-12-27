//! A peer callback cannot revoke an already committed transfer.
use ritsu::{
    channel::{self, pipe::pipe, rendezvous},
    io::{AsyncRead, AsyncWrite},
    LocalExecutor,
};
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Failing(AtomicUsize);
impl Wake for Failing {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
        panic!("wake after commit");
    }
}
fn park<F: Future>(future: Pin<&mut F>) -> Arc<Failing> {
    let count = Arc::new(Failing::default());
    let waker = Waker::from(count.clone());
    assert!(future.poll(&mut Context::from_waker(&waker)).is_pending());
    count
}

#[test]
fn receive_returns_committed_payload_on_all_fifo_paths() {
    let executor = LocalExecutor::new();
    for path in 0..4 {
        let (tx, rx) = channel::bounded(1);
        let payload = Arc::new(path);
        tx.try_send(payload.clone()).unwrap();
        let mut send = std::pin::pin!(tx.send(Arc::new(7)));
        let count = park(send.as_mut());
        let value = match path {
            0 => rx.try_recv().unwrap(),
            1 => executor.run_until(rx.recv()).unwrap(),
            2 => rx.recv_blocking().unwrap(),
            _ => {
                let mut batch = VecDeque::new();
                rx.recv_batch_blocking(&mut batch).unwrap();
                assert_eq!(batch.len(), 1);
                batch.pop_front().unwrap()
            }
        };
        assert!(Arc::ptr_eq(&value, &payload));
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        executor.run_until(send).unwrap();
        assert_eq!(*rx.try_recv().unwrap(), 7);
    }
}

#[test]
fn sender_reports_success_after_reader_callback_failure() {
    let executor = LocalExecutor::new();
    for immediate in [true, false] {
        let (tx, rx) = channel::bounded(1);
        let mut recv = std::pin::pin!(rx.recv());
        let count = park(recv.as_mut());
        if immediate {
            tx.try_send(9).unwrap();
        } else {
            executor.run_until(tx.send(9)).unwrap();
        }
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert_eq!(executor.run_until(recv), Ok(9));
    }
}

#[test]
fn both_rendezvous_endpoints_keep_the_match() {
    let executor = LocalExecutor::new();
    for immediate in [true, false] {
        let (tx, rx) = rendezvous::channel();
        let mut send = std::pin::pin!(tx.send(1));
        let count = park(send.as_mut());
        let value = if immediate {
            rx.try_recv().unwrap()
        } else {
            executor.run_until(rx.recv()).unwrap()
        };
        assert_eq!(value, 1);
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        executor.run_until(send).unwrap();

        let mut recv = std::pin::pin!(rx.recv());
        let count = park(recv.as_mut());
        let (sent, received) = executor.run_until(ritsu::future::join(tx.send(2), recv));
        assert_eq!((sent, received), (Ok(()), Ok(2)));
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn byte_counts_and_order_survive_peer_wake_failure() {
    let executor = LocalExecutor::new();
    let (mut reader, mut writer) = pipe(1);
    let mut byte = [0u8];
    {
        let mut read = std::pin::pin!(reader.read(&mut byte));
        let count = park(read.as_mut());
        assert_eq!(executor.run_until(writer.write(b"a")).unwrap(), 1);
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert_eq!(executor.run_until(read).unwrap(), 1);
    }
    assert_eq!(&byte, b"a");
    executor.run_until(writer.write_all(b"b")).unwrap();
    let mut write = std::pin::pin!(writer.write(b"c"));
    let count = park(write.as_mut());
    assert_eq!(executor.run_until(reader.read(&mut byte)).unwrap(), 1);
    assert_eq!(&byte, b"b");
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(executor.run_until(write).unwrap(), 1);
    assert_eq!(executor.run_until(reader.read(&mut byte)).unwrap(), 1);
    assert_eq!(&byte, b"c");
}

#[test]
fn closing_last_reader_finishes_all_callbacks_before_dropping_payloads() {
    #[derive(Debug)]
    struct Message(bool);
    impl Drop for Message {
        fn drop(&mut self) {
            if self.0 {
                panic!("discarded payload");
            }
        }
    }
    let (tx, rx) = channel::bounded(1);
    tx.try_send(Message(true)).unwrap();
    let mut first = std::pin::pin!(tx.send(Message(false)));
    let mut second = std::pin::pin!(tx.send(Message(false)));
    let a = park(first.as_mut());
    let b = park(second.as_mut());
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(rx))).unwrap_err();
    assert_eq!(
        failure.downcast_ref::<&'static str>(),
        Some(&"discarded payload")
    );
    assert_eq!(a.0.load(Ordering::Relaxed), 1);
    assert_eq!(b.0.load(Ordering::Relaxed), 1);
    let executor = LocalExecutor::new();
    assert!(executor.run_until(first).is_err());
    assert!(executor.run_until(second).is_err());
}

#[test]
fn final_producer_drop_isolates_observers_in_both_queue_kinds() {
    let executor = LocalExecutor::new();
    let (tx, rx) = channel::bounded::<u8>(1);
    let mut recv = std::pin::pin!(rx.recv());
    let count = park(recv.as_mut());
    drop(tx);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(executor.run_until(recv), Err(channel::RecvError));

    let (tx, rx) = rendezvous::channel::<u8>();
    let mut recv = std::pin::pin!(rx.recv());
    let count = park(recv.as_mut());
    drop(tx);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(executor.run_until(recv), Err(channel::RecvError));
}

#[test]
fn pipe_half_drop_preserves_eof_and_broken_pipe() {
    let executor = LocalExecutor::new();
    let (mut reader, writer) = pipe(1);
    let mut buf = [0u8; 1];
    let mut read = std::pin::pin!(reader.read(&mut buf));
    let count = park(read.as_mut());
    drop(writer);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(executor.run_until(read).unwrap(), 0);

    let (reader, mut writer) = pipe(1);
    executor.run_until(writer.write_all(b"a")).unwrap();
    let mut write = std::pin::pin!(writer.write(b"b"));
    let count = park(write.as_mut());
    drop(reader);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(
        executor.run_until(write).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
}

#[test]
fn a_selected_reader_keeps_its_payload_when_the_writer_refills_then_panics() {
    struct Refill(channel::Sender<Arc<()>>, Arc<()>);
    impl Wake for Refill {
        fn wake(self: Arc<Self>) {
            self.0.try_send(self.1.clone()).unwrap();
            panic!("refilled during the wake");
        }
    }

    let (tx, rx) = channel::bounded(1);
    let mut reader = std::pin::pin!(rx.recv());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(reader.as_mut().poll(&mut cx).is_pending());
    let item = Arc::new(());
    tx.try_send(item.clone()).unwrap();
    let input = Arc::new(());
    let mut writer = std::pin::pin!(tx.send(input.clone()));
    let other = Arc::new(());
    let callback = Waker::from(Arc::new(Refill(tx.clone(), other.clone())));
    assert!(writer
        .as_mut()
        .poll(&mut Context::from_waker(&callback))
        .is_pending());

    let executor = LocalExecutor::new();
    let received = executor.run_until(reader).unwrap();
    assert!(Arc::ptr_eq(&received, &item));
    assert!(writer.as_mut().poll(&mut cx).is_pending());
    assert!(Arc::ptr_eq(&rx.try_recv().unwrap(), &other));
    assert!(matches!(
        tx.try_send(Arc::new(())),
        Err(channel::TrySendError::Full(_))
    ));
    executor.run_until(writer).unwrap();
    assert!(Arc::ptr_eq(&rx.try_recv().unwrap(), &input));
}

#[test]
fn cancelling_an_overdue_reader_releases_one_item_and_one_writer_turn() {
    struct Race(
        channel::Receiver<Arc<()>>,
        std::sync::Mutex<Option<Arc<()>>>,
    );
    impl Wake for Race {
        fn wake(self: Arc<Self>) {
            let value = self.0.try_recv().unwrap();
            *self.1.lock().unwrap() = Some(value);
            panic!("reader lost to the immediate receive");
        }
    }

    let (tx, rx) = channel::bounded(1);
    let mut cx = Context::from_waker(Waker::noop());
    let mut head = Box::pin(rx.recv());
    assert!(head.as_mut().poll(&mut cx).is_pending());
    tx.try_send(Arc::new(())).unwrap();
    drop(rx.try_recv().unwrap());
    assert!(head.as_mut().poll(&mut cx).is_pending());

    let race = Arc::new(Race(rx.clone(), std::sync::Mutex::new(None)));
    let callback = Waker::from(race.clone());
    let mut second = std::pin::pin!(rx.recv());
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(&callback))
        .is_pending());
    let item = Arc::new(());
    tx.try_send(item.clone()).unwrap();
    let input = Arc::new(());
    let mut pending = std::pin::pin!(tx.send(input.clone()));
    let writer = park(pending.as_mut());
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(head)));
    assert_eq!(
        failure.unwrap_err().downcast_ref::<&str>(),
        Some(&"reader lost to the immediate receive")
    );
    let claimed = race.1.lock().unwrap().take().unwrap();
    assert!(Arc::ptr_eq(&claimed, &item));
    assert_eq!(writer.0.load(Ordering::Relaxed), 1);
    assert!(second.as_mut().poll(&mut cx).is_pending());
    let executor = LocalExecutor::new();
    executor.run_until(pending).unwrap();
    assert!(Arc::ptr_eq(&executor.run_until(second).unwrap(), &input));
}
