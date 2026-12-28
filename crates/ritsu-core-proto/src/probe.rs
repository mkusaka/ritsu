//! What tools and tests get to know about the workers. Without the features `diagnostics` and
//! `test-clock` this has no size, and its functions are empty.
#[cfg(feature = "test-clock")]
use crate::{base::TestClock, sys::sync::Mutex};
#[cfg(feature = "test-clock")]
use std::{
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    task::Waker,
};

pub(crate) struct Probe {
    /// The names of the futures that each worker polls or destroys.
    #[cfg(feature = "diagnostics")]
    labels: Box<[crate::base::Labels]>,
    #[cfg(feature = "test-clock")]
    turns: Turns,
}

#[cfg(feature = "test-clock")]
#[derive(Default)]
struct Turns {
    /// Tasks that are queued or run.
    busy: AtomicUsize,
    driven: Mutex<Driven>,
}

/// While somebody drives the tasks of a runtime with a test clock.
#[cfg(feature = "test-clock")]
#[derive(Default)]
struct Driven {
    clock: Option<TestClock>,
    /// Called when no task is left that could run. Shared, because a clone of a waker is code of a
    /// user, and each turn takes this lock.
    idle: Option<std::sync::Arc<Waker>>,
}

#[cfg_attr(
    not(all(feature = "diagnostics", feature = "test-clock")),
    allow(clippy::unused_self)
)]
impl Probe {
    pub(crate) fn new(_workers: usize) -> Self {
        Self {
            #[cfg(feature = "diagnostics")]
            labels: (0.._workers).map(|_| Default::default()).collect(),
            #[cfg(feature = "test-clock")]
            turns: Turns::default(),
        }
    }

    /// Call on the thread of the worker, before it has a task.
    pub(crate) fn enter(&self, _worker: usize) {
        #[cfg(feature = "diagnostics")]
        self.labels[_worker].publish();
    }

    /// The innermost future with a name that a worker polls or destroys now.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn name(&self, worker: usize) -> Option<&'static str> {
        self.labels[worker].innermost()
    }

    /// A task can run now. Call this before anybody can take it.
    #[inline(always)]
    pub(crate) fn gained(&self) {
        #[cfg(feature = "test-clock")]
        self.turns.busy.fetch_add(1, SeqCst);
    }

    /// Run a turn, under the test clock if there is one. The result is the task if it has to be
    /// queued again. If not, it cannot run any more. What it woke was counted before.
    #[cfg(feature = "test-clock")]
    pub(crate) fn turn<T>(&self, run: impl FnOnce() -> Option<T>) -> Option<T> {
        let clock = self.turns.driven.lock().unwrap().clock.clone();
        let again = match clock {
            Some(clock) => clock.enter(run),
            None => run(),
        };
        if again.is_none() && self.turns.busy.fetch_sub(1, SeqCst) == 1 {
            let idle = self.turns.driven.lock().unwrap().idle.clone();
            if let Some(idle) = idle {
                crate::task::call(Waker::clone(&idle));
            }
        }
        again
    }
}

#[cfg(feature = "test-clock")]
impl Probe {
    pub(crate) fn is_busy(&self) -> bool {
        self.turns.busy.load(SeqCst) > 0
    }

    pub(crate) fn call_when_idle(&self, waker: &Waker) {
        let waker = std::sync::Arc::new(waker.clone());
        let old = self.turns.driven.lock().unwrap().idle.replace(waker);
        crate::task::discard(old);
    }

    /// All turns run under this clock until the result is dropped.
    ///
    /// # Panics
    /// Panics if another clock is there already.
    pub(crate) fn drive<'a>(&'a self, clock: &TestClock) -> impl Drop + use<'a> {
        struct Release<'a>(&'a Probe);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                let driven = std::mem::take(&mut *self.0.turns.driven.lock().unwrap());
                crate::task::discard(driven);
            }
        }
        let mut driven = self.turns.driven.lock().unwrap();
        let busy = driven.clock.is_some();
        if !busy {
            driven.clock = Some(clock.clone());
        }
        drop(driven);
        assert!(!busy, "another test clock already drives this runtime");
        Release(self)
    }
}
