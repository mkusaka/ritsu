//! Private native driver checks shared by epoll and kqueue.
use super::*;
use std::{
    future::Future,
    io::Write,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Count(AtomicUsize);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn blocked(_: &UnixStream) -> io::Result<()> {
    Err(io::ErrorKind::WouldBlock.into())
}

fn readable(reactor: &Reactor, events: &mut Events) {
    // A writable event can arrive separately. Keep the actual readable
    // batch intact so the caller can defer its dispatch across reuse.
    let timeout = Some(Duration::from_secs(1));
    for _ in 0..4 {
        reactor.wait(events, timeout).unwrap();
        #[cfg(target_os = "linux")]
        let ready = events.iter().any(|e| { e.flags }.contains(Flags::IN));
        #[cfg(target_os = "macos")]
        let ready = events.iter().any(|e| matches!(e.filter(), Filter::Read(_)));
        if ready {
            return;
        }
    }
    panic!("no readable event");
}

#[test]
fn sparse_native_batch_delivers_every_live_callback_once() {
    struct Record(usize, Arc<Mutex<Vec<usize>>>);
    impl Wake for Record {
        fn wake(self: Arc<Self>) {
            self.1.lock().unwrap().push(self.0);
            if self.0 == 31 {
                panic!("detached callback failed");
            }
        }
    }

    let reactor = Reactor::create().unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    let fd = Async::register(stream, reactor.clone()).unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut readers = Vec::new();
    for i in 0..129 {
        let mut op = Box::pin(fd.read_with(blocked));
        for label in [i + 1000, i] {
            let waker = Waker::from(Arc::new(Record(label, log.clone())));
            let mut cx = Context::from_waker(&waker);
            assert!(op.as_mut().poll(&mut cx).is_pending());
        }
        readers.push(Some(op));
    }
    // Cancel after enrollment so later readers cannot refill the head.
    for i in (0..129).step_by(3) {
        readers[i] = None;
    }
    peer.write_all(&[1]).unwrap();
    let mut events = Events::with_capacity(4);
    readable(&reactor, &mut events);
    reactor.dispatch(&mut events);
    let expected: Vec<_> = (0..129).filter(|i| i % 3 != 0).collect();
    assert_eq!(*log.lock().unwrap(), expected);
    drop(readers);
    fd.interest.readers.notify_guarded();
    assert_eq!(*log.lock().unwrap(), expected);
}

#[test]
fn stale_native_batch_cannot_wake_reregistered_readers() {
    let reactor = Reactor::create().unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    peer.write_all(&[1]).unwrap();
    let original = Async::register(stream, reactor.clone()).unwrap();
    let held = original.shared_interest().clone();
    let mut events = Events::with_capacity(4);
    readable(&reactor, &mut events);

    // Reuse the descriptor while the old event and upgraded route exist.
    let current = Async::register(original.into_inner().unwrap(), reactor.clone()).unwrap();
    let first = Arc::new(Count::default());
    let replaced = Arc::new(Count::default());
    let last = Arc::new(Count::default());
    let mut a = std::pin::pin!(current.read_with(blocked));
    let mut b = std::pin::pin!(current.read_with(blocked));
    let waker = Waker::from(first.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(a.as_mut().poll(&mut cx).is_pending());
    for count in [&replaced, &last] {
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(b.as_mut().poll(&mut cx).is_pending());
    }
    held.readers.notify_guarded();
    reactor.dispatch(&mut events);
    for count in [&first, &replaced, &last] {
        assert_eq!(count.0.load(Ordering::Relaxed), 0);
    }

    // The byte remains readable. Only the new token can wake the pair.
    readable(&reactor, &mut events);
    reactor.dispatch(&mut events);
    assert_eq!(first.0.load(Ordering::Relaxed), 1);
    assert_eq!(replaced.0.load(Ordering::Relaxed), 0);
    assert_eq!(last.0.load(Ordering::Relaxed), 1);
}
