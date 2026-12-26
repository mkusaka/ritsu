//! A token bucket shared by many tasks.
use super::{Clock, Monotonic};
use std::{num::NonZeroU32, sync::Mutex, time::Duration};

struct Bucket {
    tokens: u32,
    // Start of the refill period in progress.
    since: Duration,
    // Acquires that did not find enough tokens and are not finished.
    waiting: usize,
}

/// Limits a rate with bursts. The bucket starts full and gains one token
/// per period until it holds its capacity.
///
/// Waiters are served in FIFO order. A large request at the front is not
/// overtaken by smaller ones. Share the limiter by reference or in an
/// [Arc](std::sync::Arc).
///
/// Tokens for a waiter are accounted at the time they accrued, not when its
/// task ran. A late task therefore does not lower the rate. If several tasks
/// run late, their acquires can complete together.
pub struct RateLimiter<C = Monotonic> {
    clock: C,
    capacity: NonZeroU32,
    period: Duration,
    // Held only for arithmetic.
    bucket: Mutex<Bucket>,
    // Orders the waiters. The one at the front keeps it while it sleeps.
    turn: crate::sync::Mutex<()>,
}

/// The request is larger than the bucket and can never succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExceedsCapacity;
impl std::fmt::Display for ExceedsCapacity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("request exceeds the rate limiter capacity")
    }
}
impl std::error::Error for ExceedsCapacity {}

/// Why [RateLimiter::try_acquire] took no tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limited {
    /// Enough tokens accrue after this time if nobody else takes them.
    RetryAfter(Duration),
    /// Another task is waiting for tokens and goes first.
    Queued,
    /// The request can never succeed.
    ExceedsCapacity,
}

/// Counts one waiter until it has its tokens or gives up.
struct Waiting<'a>(&'a Mutex<Bucket>);
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().waiting -= 1;
    }
}

impl RateLimiter {
    /// Allow bursts of `capacity` and one more token per `period`.
    ///
    /// # Panics
    /// Panics if the period is zero.
    pub fn new(capacity: NonZeroU32, period: Duration) -> Self {
        Self::with_clock(Monotonic::new(), capacity, period)
    }
}

impl<C: Clock> RateLimiter<C> {
    /// Like [new](RateLimiter::new) on the given clock.
    ///
    /// # Panics
    /// Panics if the period is zero.
    pub fn with_clock(clock: C, capacity: NonZeroU32, period: Duration) -> Self {
        assert!(!period.is_zero(), "the refill period must be positive");
        let bucket = Mutex::new(Bucket {
            tokens: capacity.get(),
            since: clock.now(),
            waiting: 0,
        });
        Self {
            clock,
            capacity,
            period,
            bucket,
            turn: crate::sync::Mutex::new(()),
        }
    }

    /// Take `n` tokens for a request that arrived at the given time, or
    /// return when they accrue. The bucket is only filled up to the arrival.
    /// From then on it owes its tokens to the request and cannot overflow.
    fn take(
        &self,
        bucket: &mut Bucket,
        n: u32,
        arrival: Duration,
        now: Duration,
    ) -> Result<(), Duration> {
        let elapsed = arrival.saturating_sub(bucket.since);
        let gained = elapsed.as_nanos() / self.period.as_nanos();
        let missing = self.capacity.get() - bucket.tokens;
        if gained >= u128::from(missing) {
            // A full bucket does not accrue. The next period starts now,
            // unless another thread already recorded a later time.
            bucket.tokens = self.capacity.get();
            bucket.since = bucket.since.max(arrival);
        } else {
            let gained = gained as u32;
            bucket.tokens += gained;
            bucket.since += self.period * gained;
        }
        if let Some(left) = bucket.tokens.checked_sub(n) {
            bucket.tokens = left;
            return Ok(());
        }
        let accrual = self.period.saturating_mul(n - bucket.tokens);
        let due = bucket.since.saturating_add(accrual);
        if now < due {
            return Err(due);
        }
        bucket.tokens = 0;
        bucket.since = due;
        Ok(())
    }

    /// Take `n` tokens without waiting.
    pub fn try_acquire(&self, n: u32) -> Result<(), Limited> {
        if n > self.capacity.get() {
            return Err(Limited::ExceedsCapacity);
        }
        let now = self.clock.now();
        let mut bucket = self.bucket.lock().unwrap();
        if bucket.waiting > 0 {
            return Err(Limited::Queued);
        }
        self.take(&mut bucket, n, now, now)
            .map_err(|due| Limited::RetryAfter(due.saturating_sub(now)))
    }

    /// Wait for `n` tokens and take them.
    ///
    /// Tokens are taken only when this completes. Dropping a pending acquire
    /// takes none, leaves the queue and lets the next waiter go on.
    pub async fn acquire(&self, n: u32) -> Result<(), ExceedsCapacity> {
        if n > self.capacity.get() {
            return Err(ExceedsCapacity);
        }
        crate::coop::checkpoint().await;
        let arrival = self.clock.now();
        {
            let mut bucket = self.bucket.lock().unwrap();
            if bucket.waiting == 0 && self.take(&mut bucket, n, arrival, arrival).is_ok() {
                return Ok(());
            }
            bucket.waiting += 1;
        }
        // Dropped in reverse order. The turn passes on after the count.
        let _turn;
        let _waiting = Waiting(&self.bucket);
        _turn = self.turn.lock().await;
        loop {
            let now = self.clock.now();
            let taken = self.take(&mut self.bucket.lock().unwrap(), n, arrival, now);
            match taken {
                Ok(()) => return Ok(()),
                Err(due) => drop(self.clock.sleep_until(due).await),
            }
        }
    }
}
