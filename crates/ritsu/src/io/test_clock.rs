//! A clock that tests can stop and move. It replaces the process-wide clock
//! only for code that runs under it, so parallel tests do not affect each other.
use super::{
    check_clock, clock, deadline_head, elapsed, new_stamp, remove_timer, retire_wakers,
    update_timer,
};
use super::{Key, Registration};
use crate::{blocking::isolated, coop, LocalExecutor};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    future::{poll_fn, Future},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

thread_local! {
    static CURRENT: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
}

/// The clock a timer belongs to. None is the process-wide clock.
#[derive(Clone)]
pub(in crate::io) struct Source(Option<Arc<Shared>>);
impl Source {
    pub(in crate::io) fn current() -> Self {
        // Destructors of other thread locals may still create timers.
        Self(CURRENT.try_with(|c| c.borrow().clone()).unwrap_or(None))
    }
    pub(super) fn system() -> Self {
        Self(None)
    }
    #[cfg(feature = "runtime-debug")]
    pub(super) fn debug_wait(&self, due: Instant) -> crate::runtime_debug::Wait {
        match self.0 {
            Some(_) => {
                crate::runtime_debug::Wait::TestTimer(due.saturating_duration_since(self.now()))
            }
            None => crate::runtime_debug::Wait::Timer(due),
        }
    }
    pub(in crate::io) fn now(&self) -> Instant {
        match &self.0 {
            Some(shared) => shared.timeline.lock().unwrap().now(),
            None => Instant::now(),
        }
    }
    pub(super) fn enroll(&self, slot: &mut Option<Registration>, due: Instant, waker: &Waker) {
        let Some(shared) = &self.0 else {
            return super::enroll(slot, due, waker);
        };
        let key = shared.enroll(slot.as_ref().map(|old| old.key), due, waker);
        *slot = key.map(|key| Registration { owner: None, key });
    }
    pub(super) fn withdraw(&self, old: Registration) -> Option<Waker> {
        match &self.0 {
            Some(shared) => remove_timer(&mut shared.timeline.lock().unwrap().queue, old.key),
            None => super::withdraw(old),
        }
    }
}

struct Timeline {
    /// The time while stopped, or the time at which the clock was resumed.
    base: Instant,
    /// The real time of the last resume. None while stopped.
    resumed: Option<Instant>,
    high: u64,
    holds: usize,
    root: Option<Arc<Root>>,
    queue: BTreeMap<Key, Waker>,
}
impl Timeline {
    fn now(&self) -> Instant {
        self.resumed
            .and_then(|start| self.base.checked_add(start.elapsed()))
            .unwrap_or(self.base)
    }
}

// Lock order: relay, then timeline or the process-wide clock. No user callback
// runs under any of them.
struct Shared {
    timeline: Mutex<Timeline>,
    /// A real timer for the earliest deadline while the clock is running.
    relay: Mutex<Option<Alarm>>,
}

/// An entry of the process-wide clock. Any thread can set it, so it never
/// goes to the driver of one of them.
struct Alarm(Key);
impl Drop for Alarm {
    fn drop(&mut self) {
        crate::primitives::retire_observer(clock().withdraw(self.0));
    }
}

struct Relay(Weak<Shared>);
impl Wake for Relay {
    fn wake(self: Arc<Self>) {
        if let Some(shared) = self.0.upgrade() {
            shared.expire();
        }
    }
}

impl Shared {
    fn enroll(self: &Arc<Self>, key: Option<Key>, due: Instant, waker: &Waker) -> Option<Key> {
        let next = waker.clone();
        let mut timeline = self.timeline.lock().unwrap();
        let key = if let Some(key) = key {
            key
        } else {
            let Some(stamp) = new_stamp(timeline.high) else {
                drop(timeline);
                panic!("timer identity exhausted");
            };
            timeline.high = stamp;
            (due, stamp)
        };
        // Time moves only under this lock, so an expired entry never joins a
        // drain in progress.
        let expired = elapsed(due, timeline.now());
        let (old, unused) = update_timer(&mut timeline.queue, key, next, expired);
        let running = timeline.resumed.is_some();
        drop(timeline);
        if !expired {
            self.nudge();
            if running {
                self.expire();
            }
        }
        retire_wakers(old, unused);
        (!expired).then_some(key)
    }

    /// Wake every due timer in deadline order, then set the real timer.
    fn expire(self: &Arc<Self>) {
        loop {
            let wake = {
                let mut timeline = self.timeline.lock().unwrap();
                let now = timeline.now();
                check_clock(&mut timeline.queue, now).1
            };
            if let Some(wake) = wake {
                #[cfg(feature = "runtime-debug")]
                let _source = crate::runtime_debug::from(crate::runtime_debug::Event::Timer, 0);
                #[cfg(feature = "runtime-debug")]
                crate::runtime_debug::event(crate::runtime_debug::Event::Timer);
                let _ = isolated(|| wake.wake());
            } else if self.arm() {
                return;
            }
        }
    }

    /// Returns false if the earliest deadline has passed in the meantime.
    fn arm(self: &Arc<Self>) -> bool {
        let mut relay = self.relay.lock().unwrap();
        *relay = None;
        let due = {
            let timeline = self.timeline.lock().unwrap();
            let head = deadline_head(&timeline.queue);
            timeline.resumed.zip(head).and_then(|(start, head)| {
                start.checked_add(head.0.saturating_duration_since(timeline.base))
            })
        };
        let Some(due) = due else {
            return true;
        };
        let waker = Waker::from(Arc::new(Relay(Arc::downgrade(self))));
        if elapsed(due, Instant::now()) {
            return false;
        }
        *relay = clock().enroll(None, due, &waker).map(Alarm);
        relay.is_some()
    }

    /// Ask an executor in [TestClock::run_until] to look for idle time again.
    fn nudge(&self) {
        let root = self.timeline.lock().unwrap().root.clone();
        if let Some(waker) = root.as_ref().and_then(|root| root.executor.get()) {
            waker.wake_by_ref();
        }
    }

    fn held(&self) -> bool {
        self.timeline.lock().unwrap().holds > 0
    }

    fn advance_to_next(self: &Arc<Self>) -> bool {
        let mut timeline = self.timeline.lock().unwrap();
        if timeline.resumed.is_some() || timeline.holds > 0 {
            return false;
        }
        let Some((due, _)) = deadline_head(&timeline.queue) else {
            return false;
        };
        timeline.base = timeline.base.max(due);
        drop(timeline);
        self.expire();
        true
    }
}

/// What the tasks beside a future do that a test clock drives.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Others {
    /// One of them ran in the meantime.
    Ran,
    /// Some can run or do so now, elsewhere.
    Busy,
    /// None can run.
    Idle,
}

/// Tracks wakeups of the root future in [TestClock::run_until].
struct Root {
    woken: AtomicBool,
    executor: OnceLock<Waker>,
}
impl Wake for Root {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        if let Some(waker) = self.executor.get() {
            waker.wake_by_ref();
        }
    }
}

/// A clock for tests. It starts stopped at the current time and moves only on
/// request. Clones share the same time and can be used from any thread.
///
/// It applies to code run through [TestClock::run_until], [TestClock::enter]
/// or [TestClock::scope]. Everything else keeps the process-wide clock. A
/// timer belongs to the clock that was current when it was created. Read the
/// time with [super::now], because `Instant::now()` ignores this clock.
///
/// ```
/// use ritsu::{time::{now, sleep, TestClock}, LocalExecutor};
/// use std::time::Duration;
///
/// let hour = Duration::from_secs(3600);
/// let slept = TestClock::new().run_until(&LocalExecutor::new(), async {
///     let start = now();
///     sleep(hour).await;
///     now() - start
/// });
/// assert_eq!(slept, hour);
/// ```
#[derive(Clone)]
pub struct TestClock(Arc<Shared>);

impl Default for TestClock {
    fn default() -> Self {
        Self::new()
    }
}

impl TestClock {
    /// Create a stopped clock showing the current time.
    pub fn new() -> Self {
        Self(Arc::new(Shared {
            timeline: Mutex::new(Timeline {
                base: Instant::now(),
                resumed: None,
                high: 0,
                holds: 0,
                root: None,
                queue: BTreeMap::new(),
            }),
            relay: Mutex::new(None),
        }))
    }

    /// The time on this clock.
    pub fn now(&self) -> Instant {
        self.0.timeline.lock().unwrap().now()
    }

    /// Move the time forward in one jump and wake every timer that is now due,
    /// in deadline order. The wakers run on this thread before it returns, but
    /// the woken tasks do not. Let the executor run to observe their effects.
    ///
    /// # Panics
    /// Panics if the new time cannot be represented. The time is unchanged.
    pub fn advance(&self, duration: Duration) {
        let mut timeline = self.0.timeline.lock().unwrap();
        let Some(base) = timeline.base.checked_add(duration) else {
            drop(timeline);
            panic!("test clock overflow");
        };
        timeline.base = base;
        drop(timeline);
        self.0.expire();
    }

    /// Jump to the earliest pending deadline and wake what is due there.
    /// Returns false, without moving the time, if there is no pending timer,
    /// the clock is running or an [AutoAdvanceHold] exists.
    pub fn advance_to_next(&self) -> bool {
        self.0.advance_to_next()
    }

    /// Stop the clock at its current time. Has no effect if it is stopped.
    pub fn pause(&self) {
        let mut timeline = self.0.timeline.lock().unwrap();
        timeline.base = timeline.now();
        timeline.resumed = None;
        drop(timeline);
        self.0.expire();
        self.0.nudge();
    }

    /// Let the clock run at normal speed from its current time. Pending timers
    /// then fire through the process-wide timer thread. Has no effect if the
    /// clock is running.
    pub fn resume(&self) {
        self.0
            .timeline
            .lock()
            .unwrap()
            .resumed
            .get_or_insert_with(Instant::now);
        self.0.expire();
    }

    /// Prevent [TestClock::run_until] and [TestClock::advance_to_next] from
    /// moving the time until the returned value is dropped. Hold it while work
    /// outside the executor, such as a thread or a socket, is in progress.
    pub fn hold_auto_advance(&self) -> AutoAdvanceHold {
        self.0.timeline.lock().unwrap().holds += 1;
        AutoAdvanceHold(self.clone())
    }

    /// Make this the current clock of this thread during the call. Calls can
    /// be nested and the previous clock returns even after a panic.
    pub fn enter<T>(&self, run: impl FnOnce() -> T) -> T {
        struct Restore(Option<Arc<Shared>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _restore = Restore(CURRENT.replace(Some(self.0.clone())));
        run()
    }

    /// Make this the current clock during every poll of a future, on whichever
    /// thread it runs. Use it for tasks on [crate::Runtime] workers. Tasks
    /// spawned by the future need their own scope; there is no runtime-wide
    /// pause as in Tokio. Put a test watchdog outside the scope so it still
    /// expires in real time. Dropping the scope drops the inner future.
    ///
    /// ```
    /// use ritsu::{time::{self, TestClock}, Runtime};
    ///
    /// let runtime = Runtime::new(1, 4).unwrap();
    /// let clock = TestClock::new();
    /// let task = runtime.spawn(clock.scope(async { time::now() })).unwrap();
    /// assert_eq!(runtime.block_on(task).unwrap(), clock.now());
    /// ```
    pub fn scope<F: Future>(&self, future: F) -> impl Future<Output = F::Output> {
        let clock = self.clone();
        async move {
            let mut future = std::pin::pin!(future);
            poll_fn(|cx| clock.enter(|| future.as_mut().poll(cx))).await
        }
    }

    /// Run a future and the executor's local tasks under this clock. Whenever
    /// none of them can run, jump to the earliest pending deadline.
    ///
    /// Only this executor is checked for idleness. Waiting for a thread, a
    /// blocking job or a socket looks idle, so take a
    /// [TestClock::hold_auto_advance] for that time. To move the time only by
    /// hand, use [TestClock::enter] with [LocalExecutor::run_until] instead.
    ///
    /// # Panics
    /// Panics if called recursively on the same executor, or if another
    /// executor is already running this way under the same clock.
    pub fn run_until<F: Future>(&self, executor: &LocalExecutor, future: F) -> F::Output {
        let others = || match executor.tick() {
            true => Others::Ran,
            false => Others::Idle,
        };
        let drive = self.drive(future, others);
        self.enter(|| executor.run_until(drive))
    }

    /// The future of [TestClock::run_until] for any executor. `others` says after each poll
    /// what the other tasks do. If they are busy, the caller has to wake this future once they
    /// are not.
    pub(crate) fn drive<'a, F: Future + 'a>(
        &'a self,
        future: F,
        mut others: impl FnMut() -> Others + 'a,
    ) -> impl Future<Output = F::Output> + 'a {
        struct Release<'a>(&'a Shared);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.timeline.lock().unwrap().root = None;
            }
        }
        let root = Arc::new(Root {
            woken: AtomicBool::new(true),
            executor: OnceLock::new(),
        });
        let mut timeline = self.0.timeline.lock().unwrap();
        let busy = timeline.root.is_some();
        if !busy {
            timeline.root = Some(root.clone());
        }
        drop(timeline);
        assert!(!busy, "the test clock already drives an executor");
        let release = Release(&self.0);
        let waker = Waker::from(root.clone());
        async move {
            let _release = release;
            let mut future = std::pin::pin!(future);
            // Tasks woken while this future is parked are polled by the executor
            // itself. If they leave a timer behind, registration wakes this future.
            poll_fn(|cx| {
                root.executor.get_or_init(|| cx.waker().clone());
                loop {
                    // Work finished under a hold is visible to the checks below
                    // only if they start after its release.
                    let held = self.0.held();
                    let woken = root.woken.swap(false, Ordering::AcqRel);
                    if woken {
                        let mut cx = Context::from_waker(&waker);
                        let result = coop::scoped(|| future.as_mut().poll(&mut cx));
                        if result.is_ready() {
                            return result;
                        }
                    }
                    let others = others();
                    if woken || others == Others::Ran || (held && !self.0.held()) {
                        continue;
                    }
                    if others == Others::Busy || !self.advance_to_next() {
                        return Poll::Pending;
                    }
                }
            })
            .await
        }
    }

    #[cfg(feature = "internals")]
    pub(crate) fn current() -> Option<Self> {
        CURRENT.with_borrow(|current| current.clone().map(Self))
    }
}

/// Keeps a [TestClock] from moving by itself. Dropping it allows that again.
#[must_use = "dropping the hold allows the clock to advance"]
pub struct AutoAdvanceHold(TestClock);
impl Drop for AutoAdvanceHold {
    fn drop(&mut self) {
        self.0 .0.timeline.lock().unwrap().holds -= 1;
        self.0 .0.nudge();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    fn exhausted_timer_ids_leave_the_clock_usable() {
        let clock = TestClock::new();
        let due = clock.now() + Duration::from_secs(1);
        clock.0.timeline.lock().unwrap().high = u64::MAX;
        let failed = catch_unwind(AssertUnwindSafe(|| {
            clock.0.enroll(None, due, Waker::noop());
        }));
        assert!(failed.is_err());
        clock.advance(Duration::from_secs(1));
        assert_eq!(clock.now(), due);
    }
}
