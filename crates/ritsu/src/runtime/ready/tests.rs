use super::*;

#[test]
fn join_set_retires_the_parent_outside_the_ready_lock() {
    use std::sync::mpsc;

    struct Parent {
        ready: Arc<Ready>,
        retired: mpsc::Sender<bool>,
    }
    impl Wake for Parent {
        fn wake(self: Arc<Self>) {
            self.retired.send(false).unwrap();
        }
    }
    impl Drop for Parent {
        fn drop(&mut self) {
            self.retired.send(self.ready.0.try_lock().is_ok()).unwrap();
        }
    }

    let ready = Arc::new(Ready::default());
    let (tx, rx) = mpsc::channel();
    let mut wait = ready.next();
    for _ in 0..2 {
        let parent = Waker::from(Arc::new(Parent {
            ready: ready.clone(),
            retired: tx.clone(),
        }));
        assert!(Pin::new(&mut wait)
            .poll(&mut Context::from_waker(&parent))
            .is_pending());
    }
    assert!(rx.try_recv().unwrap(), "replacement held the lock");
    drop(wait);
    assert!(rx.try_recv().unwrap(), "cancellation held the lock");
}
