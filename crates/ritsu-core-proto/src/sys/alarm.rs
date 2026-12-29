//! When the queue ends a wait because of a timer. For queues whose alarm any thread can
//! move while another one waits.
use super::{sync::Mutex, time};
use std::time::{Duration, Instant};

#[cfg(not(ritsu_model))]
use super::DAY;
#[cfg(ritsu_model)]
const DAY: Duration = Duration::from_secs(86_400);

/// The time for which the alarm of a queue is set.
///
/// It only gets earlier until it has gone off. An alarm that was set for a cancelled timer
/// therefore ends one wait for nothing. That costs less than a system call for each
/// cancelled timer, and a server cancels nearly all of its timeouts.
#[derive(Default)]
pub struct Alarm(Mutex<Option<Instant>>);

impl Alarm {
    /// Call `set` with the time of the first timer and what is left until then, unless the
    /// alarm goes off before that anyway. Whoever adds a timer that somebody may already wait
    /// for calls this afterwards.
    ///
    /// **`first` runs under the lock.** Setting an alarm again forgets that it has gone off.
    /// With a time that was read before, a waiter could thus replace the alarm of another
    /// thread that has just gone off by a later one, and nobody would fire that timer.
    pub fn update(
        &self,
        first: impl FnOnce() -> Option<Instant>,
        set: impl FnOnce(Instant, Duration),
    ) {
        let mut current = self.0.lock().unwrap();
        let Some(due) = first() else {
            return;
        };
        let now = time::now();
        // One that has passed has gone off, and nobody has to report that here.
        if current.is_some_and(|at| now < at && at <= due) {
            return;
        }
        // Zero would switch a timerfd off.
        let left = due.saturating_duration_since(now);
        // Cache the actual timerfd horizon so the next wait rearms after a capped wait.
        let at = if left > DAY { now + DAY } else { due };
        set(at, left.clamp(Duration::from_nanos(1), DAY));
        *current = Some(at);
    }
}
