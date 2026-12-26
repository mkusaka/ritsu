use ritsu::{Cancelled, LocalExecutor};
use std::{
    future::{pending, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Observer(AtomicUsize);

impl Wake for Observer {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn shutdown_resolves_only_the_latest_observer_once() {
    for idle in [false, true] {
        let ex = LocalExecutor::new();
        let mut task = ex.spawn_local(pending::<()>());
        if idle {
            assert!(ex.tick());
        }
        let retired = Arc::new(Observer::default());
        let current = Arc::new(Observer::default());
        for observer in [&retired, &current] {
            let waker = Waker::from(observer.clone());
            assert!(Pin::new(&mut task)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        drop(ex);
        assert_eq!(retired.0.load(Ordering::Relaxed), 0);
        assert_eq!(current.0.load(Ordering::Relaxed), 1);
        assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled));
    }
}

#[test]
fn unwinding_observer_cannot_overwrite_a_committed_value() {
    struct Panicking;
    impl Wake for Panicking {
        fn wake(self: Arc<Self>) {
            panic!("observer panic after publication")
        }
    }
    let ex = LocalExecutor::new();
    let mut task = ex.spawn_local(async { String::from("committed") });
    let waker = Waker::from(Arc::new(Panicking));
    assert!(Pin::new(&mut task)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    assert!(catch_unwind(AssertUnwindSafe(|| ex.tick())).is_err());
    assert_eq!(ex.run_until(task).unwrap(), "committed");
    assert!(!ex.tick());
}

#[test]
fn panic_before_publication_cancels_and_leaves_stale_wakes_inert() {
    let ex = LocalExecutor::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let task = ex.spawn_local(std::future::poll_fn::<(), _>(move |cx| {
        tx.send(cx.waker().clone()).unwrap();
        cx.waker().wake_by_ref();
        panic!("poll panic with a pending wake")
    }));
    assert!(catch_unwind(AssertUnwindSafe(|| ex.tick())).is_err());
    assert_eq!(ex.run_until(task), Err(Cancelled));
    let replacement = ex.spawn_local(pending::<()>());
    assert!(ex.tick());
    rx.recv().unwrap().wake();
    assert!(!ex.tick());
    replacement.abort();
    assert_eq!(ex.run_until(replacement), Err(Cancelled));
}
