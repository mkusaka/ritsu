use ritsu::{
    time::{shutdown_idle_timer, Timer},
    LocalExecutor,
};
use std::{
    future::Future,
    sync::{Arc, Barrier},
    task::{Context, Waker},
    thread,
    time::Duration,
};

// The clock is process-wide. Keep these cases in one isolated binary.
#[test]
fn shutdown_and_concurrent_restart() {
    assert!(!shutdown_idle_timer().unwrap());
    {
        let mut timer = std::pin::pin!(Timer::after(Duration::from_secs(3600)));
        assert!(timer
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert!(!shutdown_idle_timer().unwrap());
    }
    assert!(shutdown_idle_timer().unwrap());

    struct Hostile;
    impl std::task::Wake for Hostile {
        fn wake(self: Arc<Self>) {
            drop(self)
        }
    }
    impl Drop for Hostile {
        fn drop(&mut self) {
            panic!("observer retired")
        }
    }
    let primary = std::panic::catch_unwind(|| {
        let waker = Waker::from(Arc::new(Hostile));
        let mut pending = std::pin::pin!(Timer::after(Duration::from_secs(3600)));
        assert!(pending
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(waker);
        panic!("primary")
    })
    .unwrap_err();
    assert_eq!(primary.downcast_ref::<&str>(), Some(&"primary"));
    assert!(shutdown_idle_timer().unwrap());
    struct Check(std::sync::mpsc::Sender<bool>);
    impl std::task::Wake for Check {
        fn wake(self: Arc<Self>) {
            self.0.send(shutdown_idle_timer().unwrap()).unwrap();
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let waker = Waker::from(Arc::new(Check(tx)));
    let mut callback = Box::pin(Timer::after(Duration::from_millis(100)));
    assert!(callback
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap());
    assert!(shutdown_idle_timer().unwrap());
    drop(callback);
    let ex = LocalExecutor::new();
    for _ in 0..if cfg!(miri) { 2 } else { 32 } {
        let mut seed = Box::pin(Timer::after(Duration::from_secs(3600)));
        assert!(seed
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        drop(seed);
        let start = Arc::new(Barrier::new(2));
        let peer = start.clone();
        let join = thread::spawn(move || {
            peer.wait();
            shutdown_idle_timer().unwrap()
        });
        start.wait();
        ex.run_until(Timer::after(Duration::from_millis(2)));
        join.join().unwrap();
        shutdown_idle_timer().unwrap();
    }
    assert!(!shutdown_idle_timer().unwrap());
}
