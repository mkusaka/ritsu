//! Waiting, repeating and limiting by time.
//!
//! | Use | For |
//! | --- | --- |
//! | [`sleep`], [`Timer`] | A delay |
//! | [`timeout`], [`timeout_at`] | A limit for an operation |
//! | [`Interval`] | Regular work |
//! | [`Retry`], [`Backoff`] | Repeating what failed, with growing delays |
//! | [`RateLimiter`] | A limited number of operations per time |
//!
//! The first three rows use the clock of the system. The policies below them take a [`Clock`], so tests can run them with virtual time from
//! [`crate::sim`].
#[cfg(feature = "test-clock")]
pub use crate::io::time::{AutoAdvanceHold, TestClock};
pub use crate::io::{
    interval::{Interval, MissedTick},
    time::{now, shutdown_idle_timer, Timer},
};
use std::{
    future::Future,
    time::{Duration, Instant},
};

mod limit;
mod rate;
mod retry;
pub use limit::{sleep, timeout, timeout_at, Elapsed};
pub use rate::{ExceedsCapacity, Limited, RateLimiter};
pub use retry::{GaveUp, Jitter, RandomSource, Retry, RetryError, SplitMix64};

/// A monotonic source of time and timers.
///
/// Instants are durations since an origin chosen by the clock. Only compare
/// values from the same clock and its clones.
pub trait Clock {
    /// A timer. Dropping it cancels the registration.
    type Sleep: Future;
    /// Time since the origin. Never decreases.
    fn now(&self) -> Duration;
    /// Complete once [now](Self::now) has reached the deadline. A deadline
    /// that the clock cannot represent never completes.
    fn sleep_until(&self, deadline: Duration) -> Self::Sleep;
}

impl<C: Clock + ?Sized> Clock for &C {
    type Sleep = C::Sleep;
    fn now(&self) -> Duration {
        (**self).now()
    }
    fn sleep_until(&self, deadline: Duration) -> C::Sleep {
        (**self).sleep_until(deadline)
    }
}

/// The clock of [Timer] and [sleep], read with [now](crate::time::now). The
/// origin is the creation of the value.
///
/// This is the operating system clock. With the `test-clock` feature it is
/// the test clock that is current for the caller. Create and use the value
/// under the same test clock.
#[derive(Clone, Copy, Debug)]
pub struct Monotonic {
    origin: Instant,
}
impl Monotonic {
    /// Start a clock at zero.
    pub fn new() -> Self {
        Self {
            origin: crate::time::now(),
        }
    }
}
impl Default for Monotonic {
    fn default() -> Self {
        Self::new()
    }
}
impl Clock for Monotonic {
    type Sleep = Timer;
    fn now(&self) -> Duration {
        crate::time::now().saturating_duration_since(self.origin)
    }
    fn sleep_until(&self, deadline: Duration) -> Timer {
        match self.origin.checked_add(deadline) {
            Some(due) => Timer::at(due),
            None => Timer::never(),
        }
    }
}

/// Virtual time with one tick per nanosecond.
impl Clock for crate::sim::Clock {
    type Sleep = crate::sim::Sleep;
    fn now(&self) -> Duration {
        // An explicit path avoids recursion into this trait method.
        Duration::from_nanos(crate::sim::Clock::now(self))
    }
    fn sleep_until(&self, deadline: Duration) -> crate::sim::Sleep {
        match u64::try_from(deadline.as_nanos()) {
            Ok(tick) => crate::sim::Clock::sleep_until(self, tick),
            Err(_) => self.dormant(),
        }
    }
}

/// Delays that grow by a constant factor up to a cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    /// The delay for attempt zero.
    pub initial: Duration,
    /// The growth per attempt. One keeps the delay constant.
    pub factor: u32,
    /// The largest delay.
    pub cap: Duration,
}
impl Backoff {
    /// Double the delay on each attempt.
    pub const fn exponential(initial: Duration, cap: Duration) -> Self {
        Self {
            initial,
            factor: 2,
            cap,
        }
    }
    /// Use the same delay every time.
    pub const fn constant(delay: Duration) -> Self {
        Self {
            initial: delay,
            factor: 1,
            cap: delay,
        }
    }
    /// The delay before retry number `attempt`, counted from zero.
    pub fn delay(&self, attempt: u32) -> Duration {
        let scale = u128::from(self.factor).saturating_pow(attempt);
        let nanos = self.initial.as_nanos().saturating_mul(scale);
        match u64::try_from(nanos) {
            Ok(nanos) => Duration::from_nanos(nanos).min(self.cap),
            // Beyond 584 years. Fall back to whole seconds.
            Err(_) => {
                let seconds = u64::try_from(nanos / 1_000_000_000).unwrap_or(u64::MAX);
                Duration::from_secs(seconds).min(self.cap)
            }
        }
    }
}
