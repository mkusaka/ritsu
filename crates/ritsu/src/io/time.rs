//! Monotonic deadlines. Every registration has a unique cancellation key.
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Condvar, Mutex, OnceLock},
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
include!("timer_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
timer_steps!(rust_items);
include!("clock_owner.rs");
clock_owner!(rust_items);
include!("deadline_steps.rs");
deadline_steps!(rust_items);
#[cfg(feature = "test-clock")]
#[path = "test_clock.rs"]
mod test_clock;
#[cfg(feature = "test-clock")]
pub(super) use test_clock::Source;
#[cfg(feature = "test-clock")]
pub use test_clock::{AutoAdvanceHold, TestClock};

type Key = (Instant, u64);

/// The clock a timer belongs to. Without `test-clock` there is only the
/// process-wide one, so this has no size and every call is direct.
#[cfg(not(feature = "test-clock"))]
#[derive(Clone)]
pub(super) struct Source;
#[cfg(not(feature = "test-clock"))]
impl Source {
    pub(super) fn current() -> Self {
        Self
    }
    pub(super) fn now(&self) -> Instant {
        Instant::now()
    }
    fn enroll(&self, key: Option<Key>, due: Instant, waker: &Waker) -> Option<Key> {
        clock().enroll(key, due, waker)
    }
    fn withdraw(&self, key: Key) -> Option<Waker> {
        clock().withdraw(key)
    }
}

/// The current time for [Timer], [super::timeout] and [super::Interval].
///
/// This is `Instant::now()` unless the `test-clock` feature is enabled and the
/// caller runs under a test clock. Use it to compute the absolute deadlines
/// passed to this module, so that the same code works with both.
pub fn now() -> Instant {
    Source::current().now()
}

#[derive(Default)]
struct Deadlines {
    worker: Option<std::thread::JoinHandle<()>>,
    high: u64,
    examined: Option<Instant>,
    waiting: Option<Instant>,
    queue: BTreeMap<Key, Waker>,
}
#[derive(Default)]
struct Clock {
    state: Mutex<Deadlines>,
    changed: Condvar,
}
fn clock() -> &'static Clock {
    static CLOCK: OnceLock<Clock> = OnceLock::new();
    CLOCK.get_or_init(Clock::default)
}

// Both destructors are user code. A second panic must not abort the process,
// and none may replace a panic that is already unwinding through this poll.
fn retire_wakers(old: Option<Waker>, unused: Option<Waker>) {
    crate::primitives::run_batch(old.into_iter().chain(unused), drop);
}

/// Join the shared timer worker when no deadlines are registered.
/// Returns false if absent, busy or called from the worker. A concurrent
/// registration can start a new worker before this function returns.
/// Do not hold locks needed by an outstanding wake callback while joining.
pub fn shutdown_idle_timer() -> std::io::Result<bool> {
    let clock = clock();
    let worker = {
        let mut state = clock.state.lock().unwrap();
        let me = std::thread::current().id();
        let on_worker = state.worker.as_ref().is_some_and(|w| w.thread().id() == me);
        let empty = state.queue.is_empty();
        let Some(worker) = detach_worker(&mut state.worker, empty, on_worker) else {
            return Ok(false);
        };
        state.waiting = None;
        // Notify before unlocking so the old waiter cannot steal a
        // notification intended for a replacement.
        clock.changed.notify_all();
        worker
    };
    worker
        .join()
        .map_err(|_| std::io::Error::other("timer worker panicked"))?;
    Ok(true)
}

impl Clock {
    fn run(&self) {
        let me = std::thread::current().id();
        let mut state = self.state.lock().unwrap();
        while drives_clock(state.worker.as_ref().map(|w| w.thread().id() == me)) {
            let now = Instant::now();
            state.examined = Some(now);
            let (wait, wake) = check_clock(&mut state.queue, now);
            state.waiting = wait;
            if let Some(wake) = wake {
                drop(state);
                let _ = crate::blocking::isolated(|| wake.wake());
                state = self.state.lock().unwrap();
            } else if let Some(due) = wait {
                state = self.changed.wait_timeout(state, due - now).unwrap().0;
            } else {
                state = self.changed.wait(state).unwrap();
            }
        }
    }

    /// Register or refresh a deadline. None means that it has expired.
    fn enroll(&'static self, key: Option<Key>, due: Instant, waker: &Waker) -> Option<Key> {
        if let Some(key) = key {
            let state = self.state.lock().unwrap();
            if state.queue.get(&key).is_some_and(|w| w.will_wake(waker)) {
                return Some(key);
            }
        }
        let next = waker.clone();
        let mut state = self.state.lock().unwrap();
        if state.worker.is_none() {
            // The worker must acquire this lock before taking its first
            // deadline. Publish its identity and the entry together.
            match std::thread::Builder::new()
                .name("ritsu-timers".into())
                .spawn(move || self.run())
            {
                Ok(worker) => state.worker = Some(worker),
                Err(error) => {
                    drop(state);
                    panic!("cannot start timer thread: {error}");
                }
            }
        }
        let key = if let Some(key) = key {
            key
        } else {
            let Some(stamp) = new_stamp(state.high) else {
                drop(state);
                panic!("timer identity exhausted");
            };
            state.high = stamp;
            (due, stamp)
        };
        // A delayed registration cannot enter the prefix that the driver
        // has already begun draining. Only the driver advances this time.
        let expired = state.examined.is_some_and(|now| elapsed(due, now));
        let (old, unused) = update_timer(&mut state.queue, key, next, expired);
        let signal = !expired && advance_sleep(&mut state.waiting, due);
        drop(state);
        if signal {
            self.changed.notify_one()
        }
        retire_wakers(old, unused);
        (!expired).then_some(key)
    }

    // Cancellation can only postpone the next deadline. A driver still
    // sleeping until this deadline will recheck early.
    fn withdraw(&self, key: Key) -> Option<Waker> {
        remove_timer(&mut self.state.lock().unwrap().queue, key)
    }
}

/// A one-shot timer. Out-of-range relative durations never fire.
///
/// A timer belongs to the clock that was current when it was created, even if
/// it is polled or reset elsewhere. After completion it stays pending until it
/// is reset. Dropping or resetting it removes its registration, but a wakeup
/// that has already been selected can still arrive.
pub struct Timer {
    source: Source,
    deadline: Option<Instant>,
    key: Option<Key>,
}
impl Timer {
    /// Fire once this much time has passed from now, not from the first poll.
    pub fn after(d: Duration) -> Self {
        let source = Source::current();
        let deadline = source.now().checked_add(d);
        Self::with_source(source, deadline)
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
            deadline,
            key: None,
        }
    }
    fn remove(&mut self) {
        if let Some(key) = unregister(&mut self.key) {
            crate::primitives::retire_observer(self.source.withdraw(key));
        }
    }
    /// Replace the deadline. Poll again to register it.
    pub fn set_at(&mut self, d: Instant) {
        self.remove();
        self.deadline = Some(d)
    }
    /// Replace the deadline with one relative to now. Poll again to register it.
    pub fn set_after(&mut self, d: Duration) {
        self.remove();
        self.deadline = self.source.now().checked_add(d)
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
        let Some(due) = self.deadline else {
            return Poll::Pending;
        };
        if elapsed(due, self.source.now()) {
            self.remove();
            self.deadline = None;
            return Poll::Ready(due);
        }
        self.key = self.source.enroll(self.key, due, cx.waker());
        if self.key.is_some() {
            Poll::Pending
        } else {
            self.deadline = None;
            Poll::Ready(due)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
