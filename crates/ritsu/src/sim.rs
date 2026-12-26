//! Deterministic drivers. Time advances and operations complete only on request.
use crate::oneshot::{channel, Receiver, Sender};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

type Key = (u64, u64);

#[derive(Default)]
struct Timeline {
    now: u64,
    serial: u64,
    timers: BTreeMap<Key, Sender<()>>,
}

/// Virtual time in application-defined ticks. It advances only through
/// [`Clock::advance`]. Clones share the same time.
///
/// ```
/// use ritsu::{sim::Clock, LocalExecutor};
///
/// let clock = Clock::default();
/// let ex = LocalExecutor::new();
/// let remote = clock.clone();
/// let task = ex.spawn_local(async move {
///     remote.sleep(10).await;
///     remote.now()
/// });
/// while ex.tick() {}
/// clock.advance(10);
/// assert_eq!(ex.run_until(task), Ok(10));
/// ```
#[derive(Clone, Default)]
pub struct Clock(Arc<Mutex<Timeline>>);

/// A future for a virtual deadline. The deadline is fixed when it is created,
/// not when first polled. Dropping it removes the timer.
pub struct Sleep {
    clock: Clock,
    key: Key,
    rx: Receiver<()>,
}

impl Clock {
    /// The current tick, starting at zero.
    pub fn now(&self) -> u64 {
        self.0.lock().unwrap().now
    }

    /// Wait until this many ticks after now, saturating at `u64::MAX`.
    pub fn sleep(&self, ticks: u64) -> Sleep {
        self.register(|now| now.saturating_add(ticks))
    }

    /// Wait until an absolute tick. Completes at once if it has passed.
    pub fn sleep_until(&self, due: u64) -> Sleep {
        self.register(|_| due)
    }

    /// Create repeating deadlines, with the same late-tick policies as
    /// [`crate::io::Interval`].
    pub fn interval_at(&self, first: u64, period: std::num::NonZeroU64) -> Interval {
        Interval {
            clock: self.clone(),
            next: Some(first),
            period,
            policy: crate::io::MissedTick::default(),
        }
    }

    fn register(&self, deadline: impl FnOnce(u64) -> u64) -> Sleep {
        let (tx, rx) = channel();
        let mut state = self.0.lock().unwrap();
        let key = (deadline(state.now), state.serial);
        state.serial = state.serial.checked_add(1).expect("timer ID exhausted");
        if key.0 <= state.now {
            drop(state);
            let _ = tx.send(());
        } else {
            state.timers.insert(key, tx);
        }
        Sleep {
            clock: self.clone(),
            key,
            rx,
        }
    }

    /// Move time forward and complete expired sleeps in deadline order. Sleeps with
    /// the same deadline complete in creation order. Time saturates at `u64::MAX`.
    pub fn advance(&self, ticks: u64) {
        let mut state = self.0.lock().unwrap();
        state.now = state.now.saturating_add(ticks);
        let mut expired = Vec::new();
        while state
            .timers
            .first_key_value()
            .is_some_and(|(key, _)| key.0 <= state.now)
        {
            expired.push(state.timers.pop_first().unwrap().1);
        }
        drop(state);
        for tx in expired {
            let _ = tx.send(());
        }
    }
}

/// Repeating virtual deadlines, created by [`Clock::interval_at`].
pub struct Interval {
    clock: Clock,
    next: Option<u64>,
    period: std::num::NonZeroU64,
    policy: crate::io::MissedTick,
}
impl Interval {
    /// Choose what happens when a tick is observed late.
    pub fn set_policy(&mut self, policy: crate::io::MissedTick) {
        self.policy = policy;
    }
    /// The next scheduled tick, or None after overflow.
    pub fn deadline(&self) -> Option<u64> {
        self.next
    }
    /// Schedule the next tick at an absolute time.
    pub fn reset_at(&mut self, first: u64) {
        self.next = Some(first);
    }
    /// Wait for the next deadline and return it. Returns None once the following
    /// deadline would overflow, until [`Interval::reset_at`]. Dropping a pending
    /// tick keeps its deadline for the next call.
    pub async fn tick(&mut self) -> Option<u64> {
        crate::coop::checkpoint().await;
        let due = self.next?;
        self.clock.sleep_until(due).await;
        let now = self.clock.now();
        let (observed, delta) = self
            .policy
            .advance(self.period.get().into(), (now - due).into());
        self.next = if observed { now } else { due }.checked_add(delta as u64);
        Some(due)
    }
}

impl Future for Sleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        Pin::new(&mut self.rx).poll(cx).map(|_| ())
    }
}
impl Drop for Sleep {
    fn drop(&mut self) {
        let entry = self.clock.0.lock().unwrap().timers.remove(&self.key);
        drop(entry);
    }
}

use std::sync::atomic::{AtomicU64, Ordering};

/// Identifies one prepared operation, unique within the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id(u64);

/// The outcome of a simulated operation.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion<T> {
    /// The buffer given to [`Driver::prepare`].
    pub buffer: T,
    /// Whether cancellation was requested before completion.
    pub cancelled: bool,
}

struct Entry<T> {
    buffer: T,
    reply: Sender<Completion<T>>,
    submitted: bool,
    cancelled: bool,
}

/// Simulates completion I/O, where a submitted operation owns its buffer until
/// it completes. Dropping the driver closes all outstanding receivers.
pub struct Driver<T>(BTreeMap<Id, Entry<T>>);
impl<T> Default for Driver<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Driver<T> {
    /// Register an operation that is not submitted yet. Dropping the receiver does
    /// not cancel it.
    pub fn prepare(&mut self, buffer: T) -> (Id, Receiver<Completion<T>>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = Id(NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("operation ID exhausted"));
        let (reply, rx) = channel();
        self.0.insert(
            id,
            Entry {
                buffer,
                reply,
                submitted: false,
                cancelled: false,
            },
        );
        (id, rx)
    }
    /// Mark an operation as in progress. Returns false if it is unknown or already
    /// submitted.
    pub fn submit(&mut self, id: Id) -> bool {
        let Some(entry) = self.0.get_mut(&id) else {
            return false;
        };
        !std::mem::replace(&mut entry.submitted, true)
    }
    /// Request cancellation. An operation that is not submitted completes at once.
    /// A submitted one keeps its buffer until [`Driver::complete`]. Returns false if
    /// it is unknown or already cancelled.
    pub fn cancel(&mut self, id: Id) -> bool {
        let Some(entry) = self.0.get_mut(&id) else {
            return false;
        };
        if std::mem::replace(&mut entry.cancelled, true) {
            return false;
        }
        if !entry.submitted {
            self.finish(id);
        }
        true
    }
    /// Finish a submitted operation and return its buffer to the receiver. Returns
    /// false if it is unknown or not submitted.
    pub fn complete(&mut self, id: Id) -> bool {
        if !self.0.get(&id).is_some_and(|e| e.submitted) {
            return false;
        }
        self.finish(id);
        true
    }
    fn finish(&mut self, id: Id) {
        let entry = self.0.remove(&id).unwrap();
        let _ = entry.reply.send(Completion {
            buffer: entry.buffer,
            cancelled: entry.cancelled,
        });
    }
}
