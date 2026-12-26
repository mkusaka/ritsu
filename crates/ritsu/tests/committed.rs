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
        if immediate {
            tx.try_send(2).unwrap();
        } else {
            executor.run_until(tx.send(2)).unwrap();
        }
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert_eq!(executor.run_until(recv), Ok(2));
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
