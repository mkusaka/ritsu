//! A token bucket shared by many tasks.
use super::{Clock, Monotonic};
use crate::sync::Mutex;
use std::{num::NonZeroU32, time::Duration};

struct Bucket {
    tokens: u32,
    // Start of the refill period in progress.
    since: Duration,
}

/// Limits a rate with bursts. The bucket starts full and gains one token
/// per period until it holds its capacity.
///
/// Waiters are served in FIFO order. A large request at the front is not
/// overtaken by smaller ones. Share the limiter by reference or in an
/// [Arc](std::sync::Arc).
pub struct RateLimiter<C = Monotonic> {
    clock: C,
    capacity: NonZeroU32,
    period: Duration,
    // The waiter at the front keeps this lock while it sleeps.
    bucket: Mutex<Bucket>,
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
        });
        Self {
            clock,
            capacity,
            period,
            bucket,
        }
    }

    /// Take `n` tokens or fail with the time from now until they accrue.
    fn take(&self, bucket: &mut Bucket, n: u32) -> Result<(), Duration> {
        let now = self.clock.now();
        let elapsed = now.saturating_sub(bucket.since);
        let gained = elapsed.as_nanos() / self.period.as_nanos();
        let missing = self.capacity.get() - bucket.tokens;
        if gained >= u128::from(missing) {
            // A full bucket does not accrue. The next period starts now.
            bucket.tokens = self.capacity.get();
            bucket.since = now;
        } else {
            let gained = gained as u32;
            bucket.tokens += gained;
            bucket.since += self.period * gained;
        }
        if let Some(left) = bucket.tokens.checked_sub(n) {
            bucket.tokens = left;
            return Ok(());
        }
        let ready = self.period.saturating_mul(n - bucket.tokens);
        Err(bucket.since.saturating_add(ready).saturating_sub(now))
    }

    /// Take `n` tokens without waiting.
    pub fn try_acquire(&self, n: u32) -> Result<(), Limited> {
        if n > self.capacity.get() {
            return Err(Limited::ExceedsCapacity);
        }
        let mut bucket = self.bucket.try_lock().ok_or(Limited::Queued)?;
        self.take(&mut bucket, n).map_err(Limited::RetryAfter)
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
        let mut bucket = self.bucket.lock().await;
        while let Err(wait) = self.take(&mut bucket, n) {
            let deadline = self.clock.now().saturating_add(wait);
            self.clock.sleep_until(deadline).await;
        }
        Ok(())
    }
}
