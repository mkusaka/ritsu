use super::*;

#[test]
fn delayed_dispatch_cannot_wake_a_reused_descriptor() {
    use std::{
        future::Future,
        sync::atomic::{AtomicUsize, Ordering},
        task::{Context, Wake, Waker},
    };

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    // Pause dispatch after upgrading the registry entry. No background poller
    // runs on this private reactor, so every wake below has a known source.
    let reactor = Reactor::create().unwrap();
    let (stream, _peer) = UnixStream::pair().unwrap();
    let mut fd = Async::register(stream, reactor.clone()).unwrap();
    let mut held = Vec::new();
    for _ in 0..8 {
        let id = reactor.table.lock().unwrap().high;
        let old = lookup(&reactor.table.lock().unwrap().live, id)
            .and_then(Weak::upgrade)
            .unwrap();
        held.push(old);
        let stream = fd.into_inner().unwrap();
        fd = Async::register(stream, reactor.clone()).unwrap();
        assert!(reactor.table.lock().unwrap().high > id);
        assert!(lookup(&reactor.table.lock().unwrap().live, id).is_none());
    }

    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let blocked = |_: &UnixStream| Err::<(), _>(io::Error::from(io::ErrorKind::WouldBlock));
    let mut read = std::pin::pin!(fd.read_with(blocked));
    let mut write = std::pin::pin!(fd.write_with(blocked));
    assert!(read.as_mut().poll(&mut cx).is_pending());
    assert!(write.as_mut().poll(&mut cx).is_pending());
    for interest in held.into_iter().rev() {
        interest.readers.notify_guarded();
        interest.writers.notify_guarded();
    }
    assert_eq!(count.0.load(Ordering::Relaxed), 0);
    fd.interest.readers.notify_guarded();
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    fd.interest.writers.notify_guarded();
    assert_eq!(count.0.load(Ordering::Relaxed), 2);
}
