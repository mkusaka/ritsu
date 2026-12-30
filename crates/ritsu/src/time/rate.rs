//! A token bucket shared by many tasks.
use super::{Clock, Monotonic};
use crate::sys::sync::Mutex;
use std::{
    future::Future,
    num::NonZeroU32,
    task::{Context, Poll, Waker},
    time::Duration,
};

#[path = "rate_steps.rs"]
mod rate_steps;
use rate_steps::{charge, matured, observed, refill, uncontended};

struct Bucket {
    tokens: u32,
    // Start of the refill period in progress.
    since: Duration,
    // The latest time that any call has read.
    seen: Duration,
    // Acquires that did not find enough tokens and are not finished.
    waiting: usize,
}

impl Bucket {
    /// Every call reads the clock before it takes the lock, since a clock is
    /// code of the user. A call that is held up in between must not act at a
    /// time before that of a call that has finished.
    fn observe(&mut self, now: Duration) -> Duration {
        self.seen = observed(self.seen, now, now > self.seen);
        self.seen
    }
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
///
/// A call can also be held up inside, for example because its thread loses the
/// processor. It then acts at the latest time that any call has read, not at
/// the older one that it read itself. So [try_acquire](Self::try_acquire) never
/// takes a token that others have already seen as gone, and its delay is exact
/// for the moment at which it took effect. An [acquire](Self::acquire) can also
/// complete at that later time, but its tokens are accounted from its own arrival.
///
/// ```
/// use ritsu::{time::{Limited, RateLimiter}, LocalExecutor};
/// use std::{num::NonZeroU32, time::Duration};
///
/// // Two at once, then one more every 10 ms.
/// let limiter = RateLimiter::new(NonZeroU32::new(2).unwrap(), Duration::from_millis(10));
/// LocalExecutor::new().run_until(async {
///     limiter.acquire(2).await.unwrap();
///     assert!(matches!(limiter.try_acquire(1), Err(Limited::RetryAfter(_))));
///     // This waits.
///     limiter.acquire(1).await.unwrap();
/// });
/// ```
pub struct RateLimiter<C = Monotonic> {
    clock: C,
    capacity: NonZeroU32,
    period: Duration,
    // Held only for arithmetic and to join the queue of `turn`.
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

/// Why [RateLimiter::try_acquire] took no tokens. Match the variant rather
/// than parsing the error message to decide when to retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limited {
    /// Enough tokens accrue after this time if nobody else takes them.
    /// The delay saturates at [Duration::MAX] for an unrepresentable deadline.
    RetryAfter(Duration),
    /// Another task is waiting for tokens and goes first.
    Queued,
    /// The request can never succeed.
    ExceedsCapacity,
}

impl std::fmt::Display for Limited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RetryAfter(delay) => write!(f, "rate limited; retry after {delay:?}"),
            Self::Queued => f.write_str("another task is waiting for tokens"),
            Self::ExceedsCapacity => ExceedsCapacity.fmt(f),
        }
    }
}
impl std::error::Error for Limited {}

/// Counts one waiter until it has its tokens or gives up.
struct Waiting<'a, C: Clock>(&'a RateLimiter<C>);
impl<C: Clock> Drop for Waiting<'_, C> {
    fn drop(&mut self) {
        // Leaves the queue also if the clock panics.
        let mut leave = Leave(&self.0.bucket, Duration::ZERO);
        // Whoever goes on after this does so no earlier than now.
        leave.1 = self.0.clock.now();
    }
}
struct Leave<'a>(&'a Mutex<Bucket>, Duration);
impl Drop for Leave<'_> {
    fn drop(&mut self) {
        let mut bucket = self.0.lock().unwrap();
        bucket.observe(self.1);
        bucket.waiting -= 1;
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
        let now = clock.now();
        let bucket = Mutex::new(Bucket {
            tokens: capacity.get(),
            since: now,
            seen: now,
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
    ) -> Result<(), Option<Duration>> {
        let elapsed = arrival.saturating_sub(bucket.since);
        let gained = elapsed.as_nanos() / self.period.as_nanos();
        let (tokens, full) = refill(bucket.tokens, self.capacity.get(), gained);
        bucket.tokens = tokens;
        if full {
            // A full bucket does not accrue. Do not move the clock back.
            bucket.since = bucket.since.max(arrival);
        } else {
            bucket.since += self.period * gained as u32;
        }
        let needed = match charge(tokens, n) {
            Ok(left) => {
                bucket.tokens = left;
                return Ok(());
            }
            Err(deficit) => deficit,
        };
        // Saturating here would let every request succeed at Duration::MAX.
        let deadline = self
            .period
            .checked_mul(needed)
            .and_then(|span| bucket.since.checked_add(span));
        let due = matured(deadline, deadline.is_some_and(|end| now >= end))?;
        bucket.tokens = 0;
        bucket.since = due;
        Ok(())
    }

    /// Take `n` tokens without waiting, or say why not. A failure takes none.
    pub fn try_acquire(&self, n: u32) -> Result<(), Limited> {
        if n > self.capacity.get() {
            return Err(Limited::ExceedsCapacity);
        }
        let now = self.clock.now();
        let mut bucket = self.bucket.lock().unwrap();
        let now = bucket.observe(now);
        if !uncontended(bucket.waiting) {
            return Err(Limited::Queued);
        }
        let result = self.take(&mut bucket, n, now, now);
        result.map_err(|due| {
            let delay = due.map_or(Duration::MAX, |end| end.saturating_sub(now));
            Limited::RetryAfter(delay)
        })
    }

    /// Wait for `n` tokens and take them. Fails at once if `n` exceeds the capacity.
    ///
    /// Tokens are taken only when this completes. Dropping a pending acquire
    /// takes none, leaves the queue and lets the next waiter go on.
    ///
    /// The first waiter keeps its turn until it has its tokens. If that future is only kept,
    /// neither polled nor dropped, all others wait, also if there are tokens for them. Drop
    /// a pending acquire, instead of keeping it across other work.
    pub async fn acquire(&self, n: u32) -> Result<(), ExceedsCapacity> {
        if n > self.capacity.get() {
            return Err(ExceedsCapacity);
        }
        crate::coop::checkpoint().await;
        let arrival = self.clock.now();
        // The checkpoint has charged this call. Without a budget the first poll
        // cannot be put off, so it always takes the turn or a place in the queue.
        let mut place = std::pin::pin!(crate::coop::unconstrained(self.turn.lock()));
        let mut turn = None;
        {
            let mut bucket = self.bucket.lock().unwrap();
            // The request keeps its own arrival, however late it gets here.
            bucket.observe(arrival);
            let first = uncontended(bucket.waiting);
            if first && self.take(&mut bucket, n, arrival, arrival).is_ok() {
                return Ok(());
            }
            bucket.waiting += 1;
            // Nobody may see the count and still get a place before this call.
            let mut cx = Context::from_waker(Waker::noop());
            if let Poll::Ready(guard) = place.as_mut().poll(&mut cx) {
                turn = Some(guard);
            }
        }
        // Dropped in reverse order. The turn passes on after the count.
        let _turn;
        let _waiting = Waiting(self);
        _turn = match turn {
            Some(guard) => guard,
            None => place.await,
        };
        loop {
            let now = self.clock.now();
            let taken = {
                let mut bucket = self.bucket.lock().unwrap();
                let now = bucket.observe(now);
                self.take(&mut bucket, n, arrival, now)
            };
            match taken {
                Ok(()) => return Ok(()),
                Err(Some(due)) => drop(self.clock.sleep_until(due).await),
                Err(None) => return std::future::pending().await,
            }
        }
    }
}
