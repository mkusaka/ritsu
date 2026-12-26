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

/// Monotonic virtual time measured in application-defined ticks.
#[derive(Clone, Default)]
pub struct Clock(Arc<Mutex<Timeline>>);

pub struct Sleep {
    clock: Clock,
    key: Key,
    rx: Receiver<()>,
}

impl Clock {
    pub fn now(&self) -> u64 {
        self.0.lock().unwrap().now
    }

    pub fn sleep(&self, ticks: u64) -> Sleep {
        self.register(|now| now.saturating_add(ticks))
    }

    pub fn sleep_until(&self, due: u64) -> Sleep {
        self.register(|_| due)
    }

    /// Repeating virtual deadlines, with the same policy as io::Interval.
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

    /// Remove expired entries under the lock and notify outside it.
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

pub struct Interval {
    clock: Clock,
    next: Option<u64>,
    period: std::num::NonZeroU64,
    policy: crate::io::MissedTick,
}
impl Interval {
    pub fn set_policy(&mut self, policy: crate::io::MissedTick) {
        self.policy = policy;
    }
    pub fn deadline(&self) -> Option<u64> {
        self.next
    }
    pub fn reset_at(&mut self, first: u64) {
        self.next = Some(first);
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id(u64);

/// An owned buffer and whether a cancellation request preceded completion.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion<T> {
    pub buffer: T,
    pub cancelled: bool,
}

struct Entry<T> {
    buffer: T,
    reply: Sender<Completion<T>>,
    submitted: bool,
    cancelled: bool,
}

/// Single-owner simulator. A driver teardown represents quiescence.
pub struct Driver<T>(BTreeMap<Id, Entry<T>>);
impl<T> Default for Driver<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Driver<T> {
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
    pub fn submit(&mut self, id: Id) -> bool {
        let Some(entry) = self.0.get_mut(&id) else {
            return false;
        };
        !std::mem::replace(&mut entry.submitted, true)
    }
    /// A submitted operation retains its buffer until the driver acknowledges it.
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
