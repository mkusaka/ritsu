use ritsu::{time::Timer, LocalExecutor};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Wake, Waker},
    time::Duration,
};

#[test]
fn private_clock_retirement_preserves_the_primary_panic() {
    struct Hostile;
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            drop(self);
        }
    }
    impl Drop for Hostile {
        fn drop(&mut self) {
            panic!("observer retired");
        }
    }
    let primary = std::panic::catch_unwind(|| {
        LocalExecutor::new().run_until(async {
            let waker = Waker::from(Arc::new(Hostile));
            let mut pending = std::pin::pin!(Timer::after(Duration::from_secs(3600)));
            assert!(pending
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            drop(waker);
            panic!("primary");
        });
    })
    .unwrap_err();
    assert_eq!(primary.downcast_ref::<&str>(), Some(&"primary"));
}

#[test]
fn concurrent_private_clocks_start_and_finish() {
    std::thread::scope(|scope| {
        let run = || {
            for _ in 0..if cfg!(miri) { 2 } else { 32 } {
                LocalExecutor::new().run_until(Timer::after(Duration::from_millis(2)));
            }
        };
        let peer = scope.spawn(run);
        run();
        peer.join().unwrap();
    });
}
