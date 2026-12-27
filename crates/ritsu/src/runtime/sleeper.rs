//! How a ticket worker sleeps: in its own readiness queue or with a thread
//! park token. Both keep one early notification.
use crate::io::worker::{attend, Attending, Driver, Parker, Poller};
use std::{
    sync::Arc,
    thread::{self, Thread},
};

/// Wakes one worker.
#[derive(Clone)]
pub(crate) enum Unparker {
    Thread(Thread),
    Driver(Arc<Parker>),
}

impl Unparker {
    /// The driver if there is one, otherwise the given thread.
    pub(super) fn choose(driver: Option<&Arc<Parker>>, thread: &Thread) -> Self {
        match driver {
            Some(parker) => Self::Driver(parker.clone()),
            None => Self::Thread(thread.clone()),
        }
    }

    #[inline]
    pub(crate) fn unpark(&self) {
        match self {
            Self::Thread(thread) => thread.unpark(),
            Self::Driver(parker) => parker.unpark(),
        }
    }
}

/// The worker's side. Create it on the worker and drop it after the tasks.
pub(super) struct Sleeper {
    poller: Option<Poller>,
    _attending: Attending,
}

impl Sleeper {
    pub(super) fn new(driver: Option<Driver>) -> Self {
        let poller = driver.map(Poller::new);
        let _attending = attend(poller.as_ref());
        Self { poller, _attending }
    }

    pub(super) fn unparker(&self) -> Unparker {
        Unparker::choose(self.poller.as_ref().map(Poller::parker), &thread::current())
    }

    /// Can return early. Check for work after every call.
    pub(super) fn park(&mut self) {
        match &mut self.poller {
            Some(poller) => poller.park(),
            None => thread::park(),
        }
    }

    /// Call once per scheduler iteration, so that a busy worker sees events.
    /// Returns true if this turn could have called user code.
    #[inline]
    pub(super) fn pass(&mut self) -> bool {
        self.poller.as_mut().is_some_and(Poller::turn)
    }
}
