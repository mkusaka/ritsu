use super::{time::Source, Timer};
use std::{
    io,
    time::{Duration, Instant},
};
include!("interval_steps.rs");
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
interval_steps!(items);

impl MissedTick {
    pub(crate) fn advance(self, period: u128, late: u128) -> (bool, u128) {
        advance_tick(self, period, late)
    }
}

/// Repeating monotonic deadlines. Dropping a pending tick cancels only its
/// registration. The next call still waits for the same scheduled instant.
/// Like a [Timer], it keeps the clock that was current when it was created.
pub struct Interval {
    source: Source,
    next: Option<Instant>,
    period: Duration,
    policy: MissedTick,
}
impl Interval {
    /// Schedule the first tick immediately. The period must be nonzero.
    pub fn new(period: Duration) -> io::Result<Self> {
        Self::at(super::now(), period)
    }
    /// Schedule the first tick at an absolute time. The period must be nonzero.
    pub fn at(first: Instant, period: Duration) -> io::Result<Self> {
        if period.is_zero() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            source: Source::current(),
            next: Some(first),
            period,
            policy: MissedTick::default(),
        })
    }
    /// Choose what happens when a tick is observed late.
    pub fn set_policy(&mut self, policy: MissedTick) {
        self.policy = policy;
    }
    /// Schedule the next tick at an absolute time and keep the period.
    pub fn reset_at(&mut self, first: Instant) {
        self.next = Some(first);
    }
    /// The next scheduled tick, or None after overflow.
    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }
    /// Wait for the next tick and return its scheduled instant. Dropping the
    /// pending call does not skip the tick. After overflow this returns None until reset.
    pub async fn tick(&mut self) -> Option<Instant> {
        crate::coop::checkpoint().await;
        let due = self.next?;
        Timer::with_source(self.source.clone(), Some(due)).await;
        let now = self.source.now();
        let (observed, delta) = self
            .policy
            .advance(self.period.as_nanos(), now.duration_since(due).as_nanos());
        // The increment is at most one representable Duration.
        let delay = Duration::new(
            (delta / 1_000_000_000) as u64,
            (delta % 1_000_000_000) as u32,
        );
        self.next = if observed { now } else { due }.checked_add(delay);
        Some(due)
    }
}
