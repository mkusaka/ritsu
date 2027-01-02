//! A self wake cannot run the task until its poll returns. Nothing else can borrow that time.
use super::*;

#[derive(Default)]
pub(super) struct Turn {
    waker: RefCell<Option<Waker>>,
    deferred: Cell<bool>,
}

impl Turn {
    pub(super) fn polling(&self) -> bool {
        self.waker.borrow().is_some()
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
                c.turn.waker.take();
            }
        }
    }
    // A custom scheduler can run a nested Runnable on this same thread.
    if std::any::TypeId::of::<H>() != std::any::TypeId::of::<Header>() {
        return Polling(None);
    }
    let worker = current().filter(|c| c.home.shared.driver.has_alarm_lookout());
    if let Some(c) = &worker {
        c.turn.waker.replace(Some(waker.clone()));
    }
    Polling(worker)
}

pub(crate) fn defer_alarm(driver: &Driver, waker: &Waker) -> bool {
    let Some(c) = current() else { return false };
    let worker = &c.home.shared.workers[c.home.worker];
    if std::ptr::eq(driver, &*c.home.shared.driver)
        && worker.queued.load(Relaxed) == 0
        && worker.pinned.load(Relaxed) == 0
        && c.turn
            .waker
            .borrow()
            .as_ref()
            .is_some_and(|w| w.will_wake(waker))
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
