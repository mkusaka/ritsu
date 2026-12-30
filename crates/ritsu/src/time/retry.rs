//! Repeat a fallible operation with growing, randomized delays.
use super::{Backoff, Clock, Monotonic};
use crate::future::{either, Either};
use std::{
    future::Future,
    hash::{BuildHasher, Hasher},
    num::NonZeroU32,
    time::Duration,
};

/// A source of random bits for [Jitter]. Closures that return `u64`
/// implement it.
pub trait RandomSource {
    /// The next 64 uniformly distributed bits.
    fn next_u64(&mut self) -> u64;
}
impl<F: FnMut() -> u64> RandomSource for F {
    fn next_u64(&mut self) -> u64 {
        self()
    }
}

/// A small generator for spreading delays. Not suitable for secrets. It is
/// not `Clone`, since copies would produce the same delays.
#[derive(Debug)]
pub struct SplitMix64(u64);
impl SplitMix64 {
    /// Start from a fixed seed for a reproducible sequence.
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }
    /// Start from the random hash keys of the standard library.
    pub fn from_entropy() -> Self {
        let hasher = std::collections::hash_map::RandomState::new().build_hasher();
        Self(hasher.finish())
    }
}
impl RandomSource for SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// How to randomize a delay so that clients do not retry in step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jitter {
    /// Use the exact delay.
    None,
    /// Choose between zero and the delay.
    Full,
    /// Choose between half the delay and the delay.
    Equal,
}
impl Jitter {
    /// Randomize one delay. Ranges are limited to 584 years.
    pub fn apply(self, delay: Duration, random: &mut impl RandomSource) -> Duration {
        let range = match self {
            Jitter::None => return delay,
            Jitter::Full => delay,
            Jitter::Equal => delay / 2,
        };
        let nanos = u64::try_from(range.as_nanos()).unwrap_or(u64::MAX);
        // Scale to an inclusive range. The product fits in 128 bits.
        let chosen = (u128::from(random.next_u64()) * (u128::from(nanos) + 1)) >> 64;
        delay - range + Duration::from_nanos(chosen as u64)
    }
}

/// Why a [Retry] stopped without success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaveUp {
    /// All attempts failed.
    Attempts,
    /// The deadline passed during an attempt, or would pass before the next.
    Deadline,
    /// The predicate rejected the error.
    NotRetryable,
}

/// The outcome of a failed [Retry].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryError<E> {
    /// Why no further attempt was made.
    pub reason: GaveUp,
    /// The number of attempts started.
    pub attempts: u32,
    /// The latest error. None if the first attempt hit the deadline.
    pub last: Option<E>,
}
impl<E: std::fmt::Display> std::fmt::Display for RetryError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = match self.reason {
            GaveUp::Attempts => "attempts exhausted",
            GaveUp::Deadline => "deadline exceeded",
            GaveUp::NotRetryable => "error is not retryable",
        };
        write!(f, "{reason} after {} attempts", self.attempts)?;
        match &self.last {
            Some(error) => write!(f, ": {error}"),
            None => Ok(()),
        }
    }
}
impl<E: std::error::Error + 'static> std::error::Error for RetryError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.last.as_ref().map(|error| error as _)
    }
}

/// A reusable retry policy.
///
/// ```
/// use ritsu::time::{Backoff, Retry};
/// use std::{num::NonZeroU32, time::Duration};
/// # ritsu::LocalExecutor::new().run_until(async {
/// let backoff = Backoff::exponential(Duration::from_millis(1), Duration::from_secs(1));
/// let value = Retry::new(NonZeroU32::new(3).unwrap(), backoff)
///     .deadline(Duration::from_secs(30))
///     .run(|attempt| async move {
///         if attempt == 0 { Err("busy") } else { Ok(attempt) }
///     })
///     .await;
/// assert_eq!(value, Ok(1));
/// # });
/// ```
pub struct Retry<C = Monotonic, R = SplitMix64> {
    clock: C,
    random: R,
    attempts: NonZeroU32,
    backoff: Backoff,
    jitter: Jitter,
    limit: Option<Duration>,
}

impl Retry {
    /// Make up to `attempts` attempts in total, with full jitter, the system
    /// clock and no deadline.
    pub fn new(attempts: NonZeroU32, backoff: Backoff) -> Self {
        Self {
            clock: Monotonic::new(),
            random: SplitMix64::from_entropy(),
            attempts,
            backoff,
            jitter: Jitter::Full,
            limit: None,
        }
    }
}

impl<C: Clock, R: RandomSource> Retry<C, R> {
    /// Choose how delays are randomized.
    pub fn jitter(mut self, jitter: Jitter) -> Self {
        self.jitter = jitter;
        self
    }
    /// Limit the total time of one run, including attempts and delays.
    pub fn deadline(mut self, limit: Duration) -> Self {
        self.limit = Some(limit);
        self
    }
    /// Use another clock.
    pub fn clock<D: Clock>(self, clock: D) -> Retry<D, R> {
        Retry {
            clock,
            random: self.random,
            attempts: self.attempts,
            backoff: self.backoff,
            jitter: self.jitter,
            limit: self.limit,
        }
    }
    /// Use another source of randomness.
    pub fn random<S: RandomSource>(self, random: S) -> Retry<C, S> {
        Retry {
            clock: self.clock,
            random,
            attempts: self.attempts,
            backoff: self.backoff,
            jitter: self.jitter,
            limit: self.limit,
        }
    }

    /// Run the operation until it succeeds or the policy gives up. See
    /// [run_if](Self::run_if).
    pub async fn run<T, E, F>(
        &mut self,
        operation: impl FnMut(u32) -> F,
    ) -> Result<T, RetryError<E>>
    where
        F: Future<Output = Result<T, E>>,
    {
        self.run_if(|_| true, operation).await
    }

    /// Run the operation until it succeeds, the policy gives up or
    /// `retryable` rejects an error.
    ///
    /// The operation receives the attempt number, counted from zero. The
    /// first attempt is always polled. An attempt that is still running at
    /// the deadline is dropped, but a result that is ready then wins. No
    /// delay is started if it would reach the deadline, and no attempt but the
    /// first starts at or after it.
    ///
    /// Dropping the returned future drops the running attempt or the delay.
    /// As with any cancellation, external effects of an attempt can remain.
    pub async fn run_if<T, E, F>(
        &mut self,
        mut retryable: impl FnMut(&E) -> bool,
        mut operation: impl FnMut(u32) -> F,
    ) -> Result<T, RetryError<E>>
    where
        F: Future<Output = Result<T, E>>,
    {
        // Without budget an attempt yields, whether or not it is ready, and would
        // then lose against a deadline that is over.
        std::future::poll_fn(crate::coop::poll_available).await;
        let start = self.clock.now();
        let deadline = self.limit.map(|limit| start.saturating_add(limit));
        let mut last = None;
        let mut attempt = 0;
        loop {
            let result = match deadline {
                None => operation(attempt).await,
                Some(at) => match either(operation(attempt), self.clock.sleep_until(at)).await {
                    Either::Left(result) => result,
                    Either::Right(_) => {
                        return Err(RetryError {
                            reason: GaveUp::Deadline,
                            attempts: attempt + 1,
                            last,
                        })
                    }
                },
            };
            let error = match result {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            let delay = self.backoff.delay(attempt);
            attempt += 1;
            let reason = if !retryable(&error) {
                Some(GaveUp::NotRetryable)
            } else if attempt == self.attempts.get() {
                Some(GaveUp::Attempts)
            } else {
                None
            };
            last = Some(error);
            let delay = self.jitter.apply(delay, &mut self.random);
            let next = self.clock.now().saturating_add(delay);
            let late = deadline.is_some_and(|at| next >= at);
            if let Some(reason) = reason.or(late.then_some(GaveUp::Deadline)) {
                return Err(RetryError {
                    reason,
                    attempts: attempt,
                    last,
                });
            }
            if !delay.is_zero() {
                self.clock.sleep_until(next).await;
            }
            // Immediate failures without a delay must not spin.
            crate::coop::checkpoint().await;
            std::future::poll_fn(crate::coop::poll_available).await;
            // The clock may have passed the deadline since the check above.
            if deadline.is_some_and(|at| self.clock.now() >= at) {
                return Err(RetryError {
                    reason: GaveUp::Deadline,
                    attempts: attempt,
                    last,
                });
            }
        }
    }
}
