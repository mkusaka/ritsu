//! A self wake cannot run the task until its poll returns. Nothing else can borrow that time.
use super::*;

#[derive(Default)]
pub(super) struct Turn {
    // Only compare addresses. The poll owns its waker until the guard drops.
    polling: Cell<Option<*const ()>>,
    table: Cell<Option<&'static std::task::RawWakerVTable>>,
    direct: Cell<Option<*const ()>>,
    deferred: Cell<bool>,
}

impl Turn {
    fn known(&self, waker: &Waker) -> bool {
        self.table
            .get()
            .is_some_and(|table| std::ptr::eq(table, waker.vtable()))
    }

    pub(super) fn direct(&self, task: &Runnable<Header>) -> bool {
        self.direct.get() == Some(task.wake_data()) && self.polling.get().is_none()
    }

    pub(super) fn owes_wait(&self) -> bool {
        self.deferred.get()
    }

    pub(super) fn transfer(&self, driver: &Driver, in_queue: bool) {
        if self.deferred.take() && !in_queue {
            driver.cover_first();
        }
    }
}

pub(crate) fn begin_poll<H: 'static>(waker: &Waker) -> impl Drop {
    struct Polling(Option<Rc<Current>>);
    impl Drop for Polling {
        fn drop(&mut self) {
            if let Some(c) = &self.0 {
                c.turn.polling.set(None);
            }
        }
    }
    // A custom scheduler can run a nested Runnable on this same thread.
    if std::any::TypeId::of::<H>() != std::any::TypeId::of::<Header>() {
        return Polling(None);
    }
    let worker = current().filter(|c| c.home.shared.driver.has_alarm_lookout());
    if let Some(c) = &worker {
        c.turn.table.set(Some(waker.vtable()));
        c.turn.polling.set(Some(waker.data()));
    }
    Polling(worker)
}

// Only a single known task callback can finish delivery without more user code.
// A vtable miss (including another task type) conservatively offers the wake.
pub(crate) fn delivering(batch: &[Waker]) -> impl Drop {
    struct Delivery(Option<(Rc<Current>, Option<*const ()>)>);
    impl Drop for Delivery {
        fn drop(&mut self) {
            if let Some((c, old)) = &self.0 {
                c.turn.direct.set(*old);
            }
        }
    }
    Delivery(current().map(|c| {
        let direct = match batch {
            [w] if c.turn.known(w) => Some(w.data()),
            _ => None,
        };
        let old = c.turn.direct.replace(direct);
        (c, old)
    }))
}

pub(crate) fn deferred_here() -> bool {
    current().is_some_and(|c| c.turn.owes_wait())
}

pub(crate) fn defer_alarm(driver: &Driver, waker: &Waker) -> bool {
    let Some(c) = current() else { return false };
    let worker = &c.home.shared.workers[c.home.worker];
    if std::ptr::eq(driver, &*c.home.shared.driver)
        && worker.queued.load(Relaxed) == 0
        && worker.pinned.load(Relaxed) == 0
        && c.turn.polling.get() == Some(waker.data())
        && c.turn.known(waker)
    {
        c.turn.deferred.set(true);
        return true;
    }
    false
}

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
    fn poll_and_delivery_guards_restore_their_own_turn() {
        let runtime = Builder::new(1)
            .replacement_candidate(false)
            .build()
            .unwrap();
        runtime
            .block_on(runtime.spawn(poll_fn(|cx| {
                let c = current().unwrap();
                let waker = cx.waker();
                let outer = delivering(std::slice::from_ref(waker));
                assert_eq!(c.turn.direct.get(), Some(waker.data()));
                {
                    let _inner = delivering(std::slice::from_ref(Waker::noop()));
                    assert!(c.turn.direct.get().is_none());
                }
                assert_eq!(c.turn.direct.get(), Some(waker.data()));
                drop(outer);
                assert!(c.turn.direct.get().is_none());
                assert!(!deferred_here());

                let guard = begin_poll::<Header>(waker);
                assert!(defer_alarm(&c.home.shared.driver, waker));
                assert!(deferred_here());
                drop(guard);
                assert!(c.turn.polling.get().is_none());
                c.turn.transfer(&c.home.shared.driver, true);
                assert!(!deferred_here());
                Poll::Ready(())
            })))
            .unwrap();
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
