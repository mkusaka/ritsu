#![cfg(target_os = "linux")]
use ritsu::{
    io::{timeout, Async},
    LocalExecutor,
};
use std::{
    future::Future,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::Arc,
    task::{Context, Wake, Waker},
    time::Duration,
};

#[test]
fn cancelled_wait_removes_observer_and_closes_original_descriptor() {
    struct Count;
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            panic!("cancelled before any data")
        }
    }
    for _ in 0..256 {
        let (a, mut b) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let id = a.get_ref().as_raw_fd();
        let descriptor = format!("/proc/self/fd/{id}");
        let original = std::fs::read_link(&descriptor).ok();
        let keep_alive = a.get_ref().try_clone().unwrap();
        let counter = Arc::new(Count);
        let waker = Waker::from(counter.clone());
        let mut read = Box::pin(a.readable());
        assert!(read
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(read);
        assert_eq!(Arc::strong_count(&counter), 2);
        b.write_all(b"z").unwrap();
        drop(a);
        if let Some(original) = original {
            assert_ne!(std::fs::read_link(descriptor).ok(), Some(original));
        }
        drop(keep_alive);
    }
}

#[test]
fn panic_in_one_listener_does_not_disable_the_shared_reactor() {
    struct Broken(std::sync::mpsc::Sender<()>);
    impl Wake for Broken {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
            panic!("failing reactor listener")
        }
    }
    let (a, mut b) = UnixStream::pair().unwrap();
    let a = Async::new(a).unwrap();
    let (seen, signal) = std::sync::mpsc::channel();
    let waker = Waker::from(Arc::new(Broken(seen)));
    let mut observer = std::pin::pin!(a.readable());
    assert!(observer
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    b.write_all(b"a").unwrap();
    signal.recv_timeout(Duration::from_secs(2)).unwrap();
    let ex = LocalExecutor::new();
    let mut buf = [0; 1];
    assert_eq!(a.get_ref().read(&mut buf).unwrap(), 1);
    let mut second = std::pin::pin!(a.readable());
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    struct Ready(std::sync::mpsc::Sender<()>);
    impl Wake for Ready {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
        }
    }
    let (sent, recv) = std::sync::mpsc::channel();
    let ready = Waker::from(Arc::new(Ready(sent)));
    assert!(second
        .as_mut()
        .poll(&mut Context::from_waker(&ready))
        .is_pending());
    b.write_all(b"b").unwrap();
    recv.recv_timeout(Duration::from_secs(2)).unwrap();
    ex.run_until(timeout(Duration::from_secs(2), second))
        .unwrap()
        .unwrap();
}
