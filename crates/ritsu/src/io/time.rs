//! Monotonic deadlines. Every registration has a unique cancellation key.
//! A timer waits in the store of the driver that polls it, or with the
//! process-wide thread if there is none. See docs/time.md.
use super::worker::{self, Store};
use crate::timed::TimedCondvar;
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, OnceLock},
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
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "deadlines.rs"]
pub(super) mod deadlines;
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

type Key = (Instant, u64);

/// Where a timer waits. None is the process-wide thread, or the test clock.
struct Registration {
    owner: Option<Arc<Store>>,
    key: Key,
}

/// Register or refresh a deadline with the driver of this thread. A timer
/// that waited elsewhere moves. The new entry comes first, so a panic in a
/// waker leaves one of the two.
fn enroll(slot: &mut Option<Registration>, due: Instant, waker: &Waker) {
    let here = worker::deadlines();
    let stays = slot
        .as_ref()
        .is_some_and(|old| old.owner.as_ref().map(Arc::as_ptr) == here.as_ref().map(Arc::as_ptr));
    let key = slot.as_ref().filter(|_| stays).map(|old| old.key);
    let key = match &here {
        Some(store) => store.enroll(key, due, waker),
        None => clock().enroll(key, due, waker),
    };
    let next = key.map(|key| Registration { owner: here, key });
    let old = std::mem::replace(slot, next);
    if let Some(old) = old.filter(|_| !stays) {
        crate::primitives::retire_observer(withdraw(old));
    }
}

fn withdraw(old: Registration) -> Option<Waker> {
    match old.owner {
        Some(store) => store.withdraw(old.key),
        None => clock().withdraw(old.key),
    }
}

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
    fn system() -> Self {
        Self
    }
    #[cfg(feature = "runtime-debug")]
    fn debug_wait(&self, due: Instant) -> crate::runtime_debug::Wait {
        crate::runtime_debug::Wait::Timer(due)
    }
    pub(super) fn now(&self) -> Instant {
        Instant::now()
    }
    fn enroll(&self, slot: &mut Option<Registration>, due: Instant, waker: &Waker) {
        enroll(slot, due, waker)
    }
    fn withdraw(&self, old: Registration) -> Option<Waker> {
        withdraw(old)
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

/// Registered timers and how far they have been fired.
#[derive(Default)]
struct Pending {
    high: u64,
    examined: Option<Instant>,
    queue: BTreeMap<Key, Waker>,
}
impl Pending {
    /// Whether this registration exists and wakes the same task.
    fn holds(&self, key: Key, waker: &Waker) -> bool {
        self.queue.get(&key).is_some_and(|w| w.will_wake(waker))
    }
    /// Only a worker that owns its timers asks for this.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn next(&self) -> Option<Instant> {
        deadline_head(&self.queue).map(|(due, _)| due)
    }
    /// The given key or a new one. None if the numbers are exhausted.
    fn identify(&mut self, key: Option<Key>, due: Instant) -> Option<Key> {
        if key.is_some() {
            return key;
        }
        self.high = new_stamp(self.high)?;
        Some((due, self.high))
    }
    /// Returns whether the deadline has expired, and the wakers to drop once
    /// the lock is free. A delayed registration cannot enter the prefix that
    /// has already begun to drain. Only `check` advances this time.
    fn place(&mut self, key: Key, next: Waker) -> (bool, Option<Waker>, Option<Waker>) {
        let expired = self.examined.is_some_and(|now| elapsed(key.0, now));
        let (old, unused) = update_timer(&mut self.queue, key, next, expired);
        (expired, old, unused)
    }
    fn withdraw(&mut self, key: Key) -> Option<Waker> {
        remove_timer(&mut self.queue, key)
    }
    /// The next deadline after `now`, or a waker that is due.
    fn check(&mut self, now: Instant) -> (Option<Instant>, Option<Waker>) {
        // Two threads can fire the timers of one owner.
        self.examined = self.examined.max(Some(now));
        check_clock(&mut self.queue, now)
    }
}

#[derive(Default)]
struct Deadlines {
    worker: Option<std::thread::JoinHandle<()>>,
    // Of the current worker. An old one that has not left yet has its own.
    changed: Arc<TimedCondvar>,
    waiting: Option<Instant>,
    pending: Pending,
}
#[derive(Default)]
struct Clock {
    state: Mutex<Deadlines>,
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

/// Join the shared timer worker when no deadlines are registered with it.
/// Timers polled by a thread with its own [driver](super::IoDriver::Worker)
/// do not use the worker and do not count.
/// Returns false if absent, busy or called from the worker. A concurrent
/// registration can start a new worker before this function returns.
/// Do not hold locks needed by an outstanding wake callback while joining.
#[cfg_attr(not(feature = "internals"), allow(dead_code))]
pub fn shutdown_idle_timer() -> std::io::Result<bool> {
    let clock = clock();
    let worker = {
        let mut state = clock.state.lock().unwrap();
        let me = std::thread::current().id();
        let on_worker = state.worker.as_ref().is_some_and(|w| w.thread().id() == me);
        let empty = state.pending.queue.is_empty();
        let Some(worker) = detach_worker(&mut state.worker, empty, on_worker) else {
            return Ok(false);
        };
        state.waiting = None;
        state.changed.notify_one();
        worker
    };
    worker
        .join()
        .map_err(|_| std::io::Error::other("timer worker panicked"))?;
    Ok(true)
}

impl Clock {
    fn run(&self, changed: &TimedCondvar) {
        let me = std::thread::current().id();
        let mut state = self.state.lock().unwrap();
        while drives_clock(state.worker.as_ref().map(|w| w.thread().id() == me)) {
            let now = Instant::now();
            let (wait, wake) = state.pending.check(now);
            state.waiting = wait;
            if let Some(wake) = wake {
                drop(state);
                #[cfg(feature = "runtime-debug")]
                let _source = crate::runtime_debug::from(crate::runtime_debug::Event::Timer, 0);
                #[cfg(feature = "runtime-debug")]
                crate::runtime_debug::event(crate::runtime_debug::Event::Timer);
                let _ = crate::blocking::isolated(|| wake.wake());
                state = self.state.lock().unwrap();
            } else if let Some(due) = wait {
                state = changed.wait_timeout(&self.state, state, due - now);
            } else {
                state = changed.wait(state).unwrap();
            }
        }
    }

    /// Register or refresh a deadline. None means that it has expired.
    fn enroll(&'static self, key: Option<Key>, due: Instant, waker: &Waker) -> Option<Key> {
        if key.is_some_and(|key| self.state.lock().unwrap().pending.holds(key, waker)) {
            return key;
        }
        let next = waker.clone();
        let mut state = self.state.lock().unwrap();
        if state.worker.is_none() {
            // The worker must acquire this lock before taking its first
            // deadline. Publish its identity and the entry together.
            let changed = Arc::<TimedCondvar>::default();
            let own = changed.clone();
            match std::thread::Builder::new()
                .name("ritsu-timers".into())
                .spawn(move || self.run(&own))
            {
                Ok(worker) => (state.worker, state.changed) = (Some(worker), changed),
                Err(error) => {
                    drop(state);
                    panic!("cannot start timer thread: {error}");
                }
            }
        }
        let Some(key) = state.pending.identify(key, due) else {
            drop(state);
            panic!("timer identity exhausted");
        };
        let (expired, old, unused) = state.pending.place(key, next);
        let signal = !expired && advance_sleep(&mut state.waiting, due);
        let signal = signal.then(|| state.changed.clone());
        drop(state);
        if let Some(changed) = signal {
            changed.notify_one()
        }
        retire_wakers(old, unused);
        (!expired).then_some(key)
    }

    // Cancellation can only postpone the next deadline. A driver still
    // sleeping until this deadline will recheck early.
    fn withdraw(&self, key: Key) -> Option<Waker> {
        self.state.lock().unwrap().pending.withdraw(key)
    }
}

/// A one-shot timer. Out-of-range relative durations never fire.
///
/// A timer belongs to the clock that was current when it was created, even if
/// it is polled or reset elsewhere. After completion it stays pending until it
/// is reset. Dropping or resetting it removes its registration, but a wakeup
/// that has already been selected can still arrive.
///
/// It can be polled on one thread and later on another. Each poll registers it
/// where it is polled. With [IoDriver::Worker](super::IoDriver::Worker) that
/// is the polling thread itself. If it blocks, the reactor can help wake
/// other threads after roughly 20 ms, not run tasks on the blocked thread.
/// See docs/time.md.
///
/// # Panics
/// A timer that is polled on a thread without its own driver waits with a thread for
/// the whole process. Polling panics if the system refuses to start that thread.
pub struct Timer {
    source: Source,
    deadline: Option<Instant>,
    key: Option<Registration>,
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
        let timer = &mut *self;
        timer.source.enroll(&mut timer.key, due, cx.waker());
        if self.key.is_some() {
            #[cfg(feature = "runtime-debug")]
            crate::runtime_debug::waiting(self.source.debug_wait(due));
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
