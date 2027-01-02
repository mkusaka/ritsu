use crate::moving_core::source::SystemAlarm;
#[cfg(any(test, feature = "test-clock"))]
use std::collections::BTreeMap;
#[cfg(feature = "test-clock")]
use std::task::Waker;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::{Duration, Instant},
};
#[cfg(feature = "test-clock")]
include!("timer_steps.rs");
#[cfg(feature = "test-clock")]
macro_rules! rust_items {
    ($stamp:item $unregister:item) => {
        $stamp
    };
}
#[cfg(feature = "test-clock")]
timer_steps!(rust_items);
include!("deadline_steps.rs");
// System deadlines now live in the core. Only the test clock owns a map here.
macro_rules! clock_items { ($hint:item $elapsed:item $($map:item)*) => { $elapsed $(#[cfg(any(test,feature="test-clock"))] $map)* }; }
deadline_steps!(clock_items);
#[cfg(feature = "test-clock")]
#[path = "test_clock.rs"]
mod test_clock;
#[cfg(feature = "test-clock")]
#[cfg_attr(not(feature = "internals"), allow(unused_imports))]
pub use test_clock::Others;
#[cfg(feature = "test-clock")]
pub(super) use test_clock::Source;
#[cfg(feature = "test-clock")]
pub use test_clock::{AutoAdvanceHold, TestClock};
#[cfg(feature = "test-clock")]
type Key = (Instant, u64);
#[cfg(not(feature = "test-clock"))]
#[derive(Clone)]
pub(super) struct Source;
#[cfg(not(feature = "test-clock"))]
impl Source {
    pub(super) fn current() -> Self {
        Self
    }
    fn system() -> Self {
        Self
    }
    pub(super) fn now(&self) -> Instant {
        Instant::now()
    }
}

/// The current time for [Timer], [timeout](crate::time::timeout) and
/// [Interval](crate::time::Interval).
///
/// This is `Instant::now()` unless the `test-clock` feature is enabled and the
/// caller runs under a test clock. Use it to compute the absolute deadlines
/// passed to this module, so that the same code works with both.
pub fn now() -> Instant {
    Source::current().now()
}
#[cfg(feature = "test-clock")]
fn retire_wakers(old: Option<Waker>, unused: Option<Waker>) {
    crate::primitives::run_batch(old.into_iter().chain(unused), drop);
}
/// One absolute deadline, registered on the first poll.
pub struct Timer {
    source: Source,
    deadline: Deadline,
}

enum Deadline {
    Idle(Option<Instant>),
    // The registration already holds the exact deadline as part of its key.
    Registered(SystemAlarm),
    #[cfg(feature = "test-clock")]
    Test(Key),
}

impl Timer {
    /// Fire once this much time has passed from now, not from the first poll.
    pub fn after(d: Duration) -> Self {
        let source = Source::current();
        let deadline = source.now().checked_add(d);
        Self::with_source(source, deadline)
    }
    /// Share a system deadline with a worker thread, even under a test clock.
    pub(crate) fn system_at(deadline: Option<Instant>) -> Self {
        Self::with_source(Source::system(), deadline)
    }
    /// Fire at an absolute time. Completes on the first poll if it has passed.
    pub fn at(d: Instant) -> Self {
        Self::with_source(Source::current(), Some(d))
    }
    /// Stay pending until the timer is reset.
    pub fn never() -> Self {
        Self::with_source(Source::current(), None)
    }
    pub(super) fn with_source(source: Source, deadline: Option<Instant>) -> Self {
        Self {
            source,
            deadline: Deadline::Idle(deadline),
        }
    }
    fn remove(&mut self) {
        match &self.deadline {
            Deadline::Idle(_) => {}
            Deadline::Registered(alarm) => self.deadline = Deadline::Idle(Some(alarm.deadline())),
            #[cfg(feature = "test-clock")]
            Deadline::Test(key) => {
                let key = *key;
                self.deadline = Deadline::Idle(Some(key.0));
                crate::primitives::retire_observer(self.source.withdraw(key));
            }
        }
    }
    /// Replace the deadline. Poll again to register it.
    pub fn set_at(&mut self, d: Instant) {
        self.remove();
        self.deadline = Deadline::Idle(Some(d));
    }
    /// Replace the deadline with one relative to now. Poll again to register it.
    pub fn set_after(&mut self, d: Duration) {
        self.remove();
        self.deadline = Deadline::Idle(self.source.now().checked_add(d));
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.remove()
    }
}
impl Future for Timer {
    type Output = Instant;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Instant> {
        let due = match &self.deadline {
            Deadline::Idle(None) => return Poll::Pending,
            Deadline::Idle(Some(due)) => *due,
            Deadline::Registered(alarm) => alarm.deadline(),
            #[cfg(feature = "test-clock")]
            Deadline::Test(key) => key.0,
        };
        if elapsed(due, self.source.now()) {
            self.remove();
            self.deadline = Deadline::Idle(None);
            return Poll::Ready(due);
        }
        let timer = &mut *self;
        #[cfg(feature = "test-clock")]
        if timer.source.is_test() {
            let mut key = match timer.deadline {
                Deadline::Test(key) => Some(key),
                _ => None,
            };
            timer.source.enroll(&mut key, due, cx.waker());
            let Some(key) = key else {
                timer.deadline = Deadline::Idle(None);
                return Poll::Ready(due);
            };
            timer.deadline = Deadline::Test(key);
            #[cfg(feature = "runtime-debug")]
            crate::runtime_debug::waiting(timer.source.debug_wait(due));
            return Poll::Pending;
        }
        #[cfg(feature = "runtime-debug")]
        crate::runtime_debug::waiting(crate::runtime_debug::Wait::Timer(due));
        if let Deadline::Registered(alarm) = &timer.deadline {
            if alarm.renew(cx.waker()) {
                return Poll::Pending;
            }
            timer.deadline = Deadline::Idle(Some(due));
        }
        timer.deadline = Deadline::Registered(SystemAlarm::register(due, cx.waker()));
        Poll::Pending
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(
        not(feature = "test-clock"),
        target_os = "linux",
        target_pointer_width = "64"
    ))]
    #[test]
    fn timer_fits_the_system_sleep_budget() {
        assert!(std::mem::size_of::<Timer>() <= 48);
        assert!(std::mem::size_of_val(&crate::time::sleep(Duration::from_secs(1))) <= 80);
    }

    #[cfg(all(feature = "test-clock", target_pointer_width = "64"))]
    #[test]
    fn virtual_and_system_registrations_share_storage() {
        assert!(std::mem::size_of::<Timer>() <= 48);
    }

    #[test]
    fn one_turn_selects_earliest_deadline_and_respects_equal_deadline_order() {
        let mut queue = BTreeMap::new();
        let now = Instant::now();
        let next = now + Duration::from_secs(1);
        let end = next + Duration::from_secs(1);
        assert_eq!(check_clock::<_, u8>(&mut queue, now), (None, None));
        for (deadline, stamp) in [(end, 1), (next, 2), (next, 3)] {
            assert_eq!(
                update_timer(&mut queue, (deadline, stamp), stamp as u8, false),
                (None, None)
            );
        }
        assert_eq!(check_clock(&mut queue, now), (Some(next), None));
        assert_eq!(check_clock(&mut queue, next), (None, Some(2)));
        let displaced = update_timer(&mut queue, (next, 3), 4, elapsed(next, next));
        assert_eq!(displaced, (Some(3), Some(4)));
        assert_eq!(check_clock(&mut queue, next), (Some(end), None));
        assert_eq!(check_clock(&mut queue, end), (None, Some(1)));
        assert!(queue.is_empty());
    }
}
