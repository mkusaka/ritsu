// A self wake cannot run the task until its poll returns. Nothing else can borrow that time.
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
