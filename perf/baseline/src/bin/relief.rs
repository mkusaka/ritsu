//! Present-core watchdog latency, following the stuck-owner worker test.
#![forbid(unsafe_code)]
use ritsu::{
    io::{Async, IoDriver},
    LocalExecutor,
};
use std::{
    future::Future,
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::{mpsc, Arc},
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

struct Signal(mpsc::Sender<Instant>);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(Instant::now());
    }
}

fn main() {
    let count: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let owner = LocalExecutor::with_io_driver(IoDriver::Worker);
    assert!(owner.polls_io());
    for _ in 0..count {
        owner.run_until(async {
            let (reader, mut writer) = UnixStream::pair().unwrap();
            let reader = Async::new(reader).unwrap();
            let mut byte = [0];
            let mut read = std::pin::pin!(reader.read_with(|mut s| s.read_exact(&mut byte)));
            let (send, woken) = mpsc::channel();
            let waker = Waker::from(Arc::new(Signal(send)));
            let mut cx = Context::from_waker(&waker);
            assert!(read.as_mut().poll(&mut cx).is_pending());
            let start = Instant::now();
            writer.write_all(&[1]).unwrap();
            match woken.recv_timeout(Duration::from_secs(1)) {
                Ok(at) => {
                    assert!(matches!(read.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
                    println!("{}", at.checked_duration_since(start).unwrap().as_nanos());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => println!("timeout"),
                Err(error) => panic!("{error}"),
            }
        });
    }
}
