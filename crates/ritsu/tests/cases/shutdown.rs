#[test]
fn a_graceful_shutdown_on_its_own_worker_panics() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 2).unwrap();
            let spawner = rt.spawner();
            let task = spawner.spawn(async move {
                let _ = rt.shutdown_graceful(Duration::ZERO, Duration::ZERO);
            });
            let error = LocalExecutor::new().run_until(task.unwrap()).unwrap_err();
            assert!(error.is_panic());
            assert!(spawner.spawn(async {}).unwrap_err().is_closed());
        }
    });
}

/// Stands still until the sender is dropped.
struct Stops(std::sync::Mutex<mpsc::Receiver<()>>);
impl std::task::Wake for Stops {
    fn wake(self: Arc<Self>) {
        let _ = self.0.lock().unwrap().recv();
    }
}

#[test]
fn a_waker_that_blocks_does_not_hold_up_a_bounded_shutdown() {
    use std::task::{Context, Waker};
    let forms: [fn(ritsu::Runtime); 3] = [
        |rt| rt.shutdown_background(),
        // A worker that ends can call the waker as well, and is reported then.
        |rt| drop(rt.shutdown_timeout(SHORT)),
        |rt| drop(rt.shutdown_graceful(SHORT, SHORT)),
    ];
    for start in runtimes::both() {
        for shut in forms {
            bounded(move || {
                let rt = start(1, 1).unwrap();
                let task = rt.spawn(pending::<()>()).unwrap();
                let (open, gate) = mpsc::channel::<()>();
                let blocks = Waker::from(Arc::new(Stops(gate.into())));
                let spawner = rt.spawner();
                let mut first = std::pin::pin!(spawner.spawn_wait(async {}));
                let waits = first.as_mut().poll(&mut Context::from_waker(&blocks));
                assert!(waits.is_pending());
                // Only the end of the shutdown can tell the main thread to open the gate.
                shut(rt);
                drop(open);
                let ex = LocalExecutor::new();
                assert!(ex.run_until(task).unwrap_err().is_cancelled());
                assert!(ex.run_until(first).unwrap_err().is_closed());
            });
        }
    }
}
