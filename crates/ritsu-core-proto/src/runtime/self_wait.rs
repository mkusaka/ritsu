//! A self wake cannot run the task until its poll returns. Nothing else can borrow that time.
include!("../../../ritsu/src/core/runtime/self_wait.rs");

#[cfg(all(test, not(ritsu_model), not(miri)))]
mod tests {
    use super::*;
    use crate::source::sleep;
    use std::{future::poll_fn, pin::Pin, sync::mpsc};

    struct Signal(mpsc::Sender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
        }
    }

    #[test]
    fn a_foreign_observer_cannot_inherit_silence() {
        let runtime = Builder::new(1)
            .replacement_candidate(false)
            .build()
            .unwrap();
        for replace in [true, false] {
            let task = runtime.spawn(poll_fn(move |cx| {
                let mut first = sleep(Duration::from_millis(20));
                assert!(Pin::new(&mut first).poll(cx).is_pending());
                assert!(current().unwrap().turn.owes_wait());
                let mut second = sleep(Duration::from_millis(30));
                let timer = if replace { &mut first } else { &mut second };
                let (send, receive) = mpsc::channel();
                let waker = Waker::from(Arc::new(Signal(send)));
                assert!(Pin::new(timer)
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending());
                receive.recv_timeout(Duration::from_secs(5)).unwrap();
                Poll::Ready(())
            }));
            runtime.block_on(task).unwrap();
        }
    }

    #[test]
    fn bare_turns_leave_time_for_two_patrols() {
        let interval = WATCH + Duration::from_micros(100) * READ_CLOCK;
        assert!(2 * interval <= Duration::from_millis(3));
    }

    #[test]
    fn a_single_forwarded_wake_does_not_wait_for_the_callback() {
        struct Forward(Waker, Mutex<mpsc::Receiver<()>>, mpsc::Sender<bool>);
        impl Wake for Forward {
            fn wake(self: Arc<Self>) {
                self.0.wake_by_ref();
                let ran = self.1.lock().unwrap().recv_timeout(Duration::from_secs(2));
                self.2.send(ran.is_ok()).unwrap();
            }
        }
        let runtime = Builder::new(2)
            .replacement_candidate(false)
            .build()
            .unwrap();
        runtime.spawner().shared().lookout.stop();
        let (send, first) = mpsc::channel();
        let (done, ran) = mpsc::channel();
        let mut ready = false;
        let task = runtime.spawn(poll_fn(move |cx| {
            if std::mem::replace(&mut ready, true) {
                done.send(()).unwrap();
                Poll::Ready(())
            } else {
                send.send(cx.waker().clone()).unwrap();
                Poll::Pending
            }
        }));
        let (result, observed) = mpsc::channel();
        let forward = Waker::from(Arc::new(Forward(
            first.recv().unwrap(),
            Mutex::new(ran),
            result,
        )));
        let mut timer = sleep(Duration::from_millis(50));
        runtime.block_on(async {
            assert!(Pin::new(&mut timer)
                .poll(&mut Context::from_waker(&forward))
                .is_pending());
        });
        assert!(observed.recv_timeout(Duration::from_secs(5)).unwrap());
        runtime.block_on(task).unwrap();
    }

    #[test]
    fn the_first_child_behind_a_poll_needs_no_clock() {
        let runtime = Builder::new(2)
            .replacement_candidate(false)
            .build()
            .unwrap();
        runtime.spawner().shared().lookout.stop();
        let task = runtime.spawn(async {
            sleep(Duration::from_millis(1)).await;
            let (send, receive) = mpsc::channel();
            Spawner::current()
                .unwrap()
                .spawn(async move { send.send(()).unwrap() })
                .detach();
            receive.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        runtime.block_on(task).unwrap();
    }
}
