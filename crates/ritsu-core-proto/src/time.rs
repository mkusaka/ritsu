//! Time for tasks. With the feature `test-clock`, code that runs under a [`TestClock`] sees that
//! one, as in `ritsu::time`. Everything else has the clock of the system and the timers of its
//! runtime. The look at busy workers always goes by the real time.
use crate::{runtime::Spawner, timers::Alarm};
use std::{
    task::Waker,
    time::{Duration, Instant},
};

#[cfg(feature = "test-clock")]
pub use crate::base::{AutoAdvanceHold, TestClock};
pub use crate::{
    source::{sleep, Sleep},
    supervise::Monotonic,
};

/// For the unit tests of the files of `ritsu`.
#[cfg(all(test, unix, not(ritsu_model)))]
pub(crate) use crate::base::timeout;

/// The current time for deadlines, on the clock of the caller.
pub fn now() -> Instant {
    Clock::current().now()
}

/// A time beyond the range ends after a century, or at the last representable instant.
pub(crate) fn later(begin: Instant, after: Duration) -> Instant {
    begin
        .checked_add(after)
        .unwrap_or_else(|| far_future(begin))
}

#[cold]
fn far_future(begin: Instant) -> Instant {
    const CENTURY: Duration = Duration::from_secs(100 * 365 * 86_400);
    if let Some(due) = begin.checked_add(CENTURY) {
        return due;
    }
    // Only a clock already near its limit needs the search.
    let (mut low, mut high) = (Duration::ZERO, CENTURY);
    let mut last = begin;
    while high - low > Duration::from_nanos(1) {
        let mid = low + (high - low) / 2;
        if let Some(due) = begin.checked_add(mid) {
            low = mid;
            last = due;
        } else {
            high = mid;
        }
    }
    last
}

#[cfg(all(test, not(ritsu_model)))]
#[test]
fn a_timeout_near_the_last_instant_saturates() {
    let mut last = Instant::now();
    for bit in (0..64).rev() {
        if let Some(next) = last.checked_add(Duration::from_secs(1 << bit)) {
            last = next;
        }
    }
    let begin = last - Duration::from_secs(1);
    let due = later(begin, Duration::MAX);
    assert!(due >= last);
    assert!(due.checked_add(Duration::from_secs(1)).is_none());
    assert_eq!(later(begin, Duration::from_secs(1)), last);
}

/// The clock that a deadline belongs to: the one that was current when it was set.
pub(crate) struct Clock {
    #[cfg(feature = "test-clock")]
    test: Option<TestClock>,
}

impl Clock {
    pub(crate) fn current() -> Self {
        Self {
            #[cfg(feature = "test-clock")]
            test: crate::base::current_test_clock(),
        }
    }

    pub(crate) fn now(&self) -> Instant {
        #[cfg(feature = "test-clock")]
        if let Some(clock) = &self.test {
            return clock.now();
        }
        crate::sys::time::now()
    }

    /// Call this waker once after that time, from a worker or from whoever moves the test clock.
    pub(crate) fn alarm(&self, spawner: &Spawner, after: Duration, waker: Waker) -> Set {
        #[cfg(feature = "test-clock")]
        if let Some(clock) = &self.test {
            let mut timer = clock.enter(|| crate::base::Timer::after(after));
            let mut context = std::task::Context::from_waker(&waker);
            if std::pin::Pin::new(&mut timer).poll(&mut context).is_ready() {
                crate::task::call(waker);
            }
            return Set::Test(timer);
        }
        Set::Core(spawner.clone(), spawner.alarm(after, waker))
    }
}

/// An alarm. Dropping it takes it back.
pub(crate) enum Set {
    Core(Spawner, Alarm),
    #[cfg(feature = "test-clock")]
    Test(#[allow(dead_code, reason = "it is there to be dropped")] crate::base::Timer),
}

impl Drop for Set {
    fn drop(&mut self) {
        match self {
            Self::Core(spawner, alarm) => spawner.cancel_alarm(*alarm),
            #[cfg(feature = "test-clock")]
            Self::Test(_) => {}
        }
    }
}

#[cfg(feature = "test-clock")]
use std::future::Future;

/// Run a future on this thread, and all tasks of the runtime, under a test clock. Whenever no
/// task can run and the future waits, the clock jumps to its next deadline. This is what
/// `TestClock::run_until` does for an executor of `ritsu`.
///
/// Waiting for a thread, a blocking job or a socket looks idle, so take a
/// [`TestClock::hold_auto_advance`] for that time. Timers that were set before this call go by the
/// clock that was current then.
///
/// # Panics
/// Panics if a test clock already drives this runtime, or this clock another executor.
#[cfg(feature = "test-clock")]
pub fn run_until<F: Future>(
    clock: &TestClock,
    runtime: &crate::runtime::Runtime,
    future: F,
) -> F::Output {
    use crate::base::Others;
    let spawner = runtime.spawner();
    let probe = spawner.probe();
    let _driven = probe.drive(clock);
    let others = || match probe.is_busy() {
        true => Others::Busy,
        false => Others::Idle,
    };
    let mut drive = std::pin::pin!(crate::base::drive(clock, future, others));
    clock.enter(|| {
        runtime.block_on(std::future::poll_fn(|context| {
            // Before the look at the tasks, so that the last one that ends is not missed.
            probe.call_when_idle(context.waker());
            drive.as_mut().poll(context)
        }))
    })
}
