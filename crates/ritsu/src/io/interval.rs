use super::Timer;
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
pub struct Interval {
    next: Option<Instant>,
    period: Duration,
    policy: MissedTick,
}
impl Interval {
    /// Schedule the first tick immediately. The period must be nonzero.
    pub fn new(period: Duration) -> io::Result<Self> {
        Self::at(Instant::now(), period)
    }
    pub fn at(first: Instant, period: Duration) -> io::Result<Self> {
        if period.is_zero() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            next: Some(first),
            period,
            policy: MissedTick::default(),
        })
    }
    pub fn set_policy(&mut self, policy: MissedTick) {
        self.policy = policy;
    }
    pub fn reset_at(&mut self, first: Instant) {
        self.next = Some(first);
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }
    /// Return the scheduled instant. After overflow this returns None until reset.
    pub async fn tick(&mut self) -> Option<Instant> {
        crate::coop::checkpoint().await;
        let due = self.next?;
        Timer::at(due).await;
        let now = Instant::now();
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
