#[cfg(verus_only)]
use vstd::prelude::*;

/// Wire error codes used by the stream layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Error {
    /// Early response flushed; stop the unread request.
    NoError = 0,
    /// Invalid sequencing, field or identifier.
    Protocol = 1,
    /// Window exceeded or overflowed.
    FlowControl = 3,
    /// The peer did not confirm our SETTINGS.
    SettingsTimeout = 4,
    /// Input after remote END_STREAM.
    StreamClosed = 5,
    /// Bad PRIORITY length.
    FrameSize = 6,
    /// No application effects; may retry.
    Refused = 7,
    /// Aborted or timed out.
    Cancel = 8,
    /// Invalid HPACK block.
    Compression = 9,
    /// Resource policy exceeded.
    EnhanceYourCalm = 11,
}

// Milli-tokens, so a series of sub-token intervals never loses a refill.
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Bucket {
    pub rate: u32,
    pub tokens: u32,
    pub at: u64,
}

#[cfg_attr(verus_only, verus_verify)]
impl Bucket {
    #[cfg_attr(verus_only, verus_spec(b =>
        requires rate <= 4096,
        ensures b.rate == rate, b.tokens == rate * 1000, b.at == 0,
    ))]
    fn new(rate: u32) -> Self {
        Self {
            rate,
            tokens: rate * 1000,
            at: 0,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires old(self).at <= now, old(self).rate <= 4096,
            old(self).tokens <= 1000 * old(self).rate,
        ensures final(self).at == now, final(self).rate == old(self).rate,
            final(self).tokens + (if r.is_ok() { 1000int } else { 0int }) <= 1000 * old(self).rate,
            final(self).tokens + (if r.is_ok() { 1000int } else { 0int })
                <= old(self).tokens + (now - old(self).at) * old(self).rate,
            r.is_err() ==> r == Err(Error::EnhanceYourCalm) && final(self).tokens < 1000,
    ))]
    fn take(&mut self, now: u64) -> Result<(), Error> {
        let delta = now - self.at;
        let elapsed = delta.min(1000) as u32;
        #[cfg(verus_only)]
        proof! {
            assert(elapsed * self.rate <= 1000 * self.rate) by (nonlinear_arith)
                requires elapsed <= 1000;
            assert(elapsed * self.rate <= delta * self.rate) by (nonlinear_arith)
                requires elapsed <= delta;
        }
        self.at = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(1000 * self.rate);
        if self.tokens < 1000 {
            return Err(Error::EnhanceYourCalm);
        }
        self.tokens -= 1000;
        Ok(())
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Cost {
    Reset,
    Local,
    Ping,
    Settings,
    Tiny,
    Priority,
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Rates(pub [Bucket; 6]);

#[cfg_attr(verus_only, verus_verify)]
impl Rates {
    #[cfg_attr(verus_only, verus_spec(s =>
        ensures s.0[0].rate == 64, s.0[1].rate == 64, s.0[2].rate == 16,
            s.0[3].rate == 8, s.0[4].rate == 4096, s.0[5].rate == 256,
            forall|i: int| 0 <= i < 6 ==> #[trigger] s.0[i].at == 0 && s.0[i].tokens == 1000 * s.0[i].rate,
    ))]
    pub(super) fn new() -> Self {
        Self([
            Bucket::new(64),
            Bucket::new(64),
            Bucket::new(16),
            Bucket::new(8),
            Bucket::new(4096),
            Bucket::new(256),
        ])
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires forall|i: int| 0 <= i < 6 ==> #[trigger] old(self).0[i].at <= now
            && old(self).0[i].rate <= 4096 && old(self).0[i].tokens <= 1000 * old(self).0[i].rate,
        ensures forall|i: int| 0 <= i < 6 ==> #[trigger] final(self).0[i].at <= now
            && final(self).0[i].rate <= 4096 && final(self).0[i].tokens <= 1000 * final(self).0[i].rate,
        cost as int == (match cost {
            Cost::Reset => 0int, Cost::Local => 1, Cost::Ping => 2,
            Cost::Settings => 3, Cost::Tiny => 4, Cost::Priority => 5,
        }),
        forall|i: int| #![trigger final(self).0[i]] 0 <= i < 6 ==> (if i == cost as int {
            final(self).0[i].at == now && final(self).0[i].rate == old(self).0[i].rate
            && final(self).0[i].tokens + (if r.is_ok() { 1000int } else { 0int }) <= 1000 * old(self).0[i].rate
            && final(self).0[i].tokens + (if r.is_ok() { 1000int } else { 0int })
                <= old(self).0[i].tokens + (now - old(self).0[i].at) * old(self).0[i].rate
        } else { final(self).0[i] == old(self).0[i] }),
    ))]
    pub(super) fn pay(&mut self, cost: Cost, now: u64) -> Result<(), Error> {
        let result = self.0[cost as usize].take(now);
        #[cfg(verus_only)]
        proof! {
            assert forall|i: int| 0 <= i < 6 implies #[trigger] self.0[i].at <= now
                && self.0[i].rate <= 4096 && self.0[i].tokens <= 1000 * self.0[i].rate by {
                assert(old(self).0[i].at <= now);
            }
        }
        result
    }
}

/// Slowest acceptable transfer while there is demand, in milliseconds and
/// bytes per second. A rate of zero requires nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub struct Pace {
    /// Longest time without progress.
    pub stall: u64,
    /// Age from which the average rate counts.
    pub grace: u64,
    /// Lowest average since the demand began.
    pub rate: u64,
}

// One continuous interval of demand. Only real progress counts, not wakeups
// or WINDOW_UPDATEs. Test the rate over the interval after the grace.
#[derive(Default)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Progress {
    pub start: u64,
    pub last: u64,
    pub bytes: u64,
}

#[cfg_attr(verus_only, verus_verify)]
impl Progress {
    #[cfg_attr(verus_only, verus_spec(p => ensures p.start == now, p.last == now, p.bytes == 0))]
    pub(super) fn begin(now: u64) -> Self {
        Self {
            start: now,
            last: now,
            bytes: 0,
        }
    }

    #[cfg_attr(verus_only, verus_spec(
        ensures final(self).start == old(self).start,
            final(self).last == (if n == 0 { old(self).last } else { now }),
            final(self).bytes == if old(self).bytes + n <= u64::MAX { old(self).bytes + n } else { u64::MAX as int },
    ))]
    pub(super) fn record(&mut self, now: u64, n: u32) {
        if n != 0 {
            self.bytes = self.bytes.saturating_add(n as u64);
            self.last = now;
        }
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires self.start <= now, self.last <= now,
        ensures r == (now - self.last >= pace.stall || (now - self.start >= pace.grace
            && self.bytes * 1000 < (now - self.start) * pace.rate)),
    ))]
    pub(super) fn slow(&self, now: u64, pace: Pace) -> bool {
        let age = now - self.start;
        #[cfg(verus_only)]
        proof! {
            assert(age * pace.rate <= 0xffff_ffff_ffff_ffff * 0xffff_ffff_ffff_ffff) by (nonlinear_arith)
                requires age <= 0xffff_ffff_ffff_ffff, pace.rate <= 0xffff_ffff_ffff_ffff;
        }
        now - self.last >= pace.stall
            || (age >= pace.grace && self.bytes as u128 * 1000 < age as u128 * pace.rate as u128)
    }
}

impl Progress {
    pub(super) fn deadline(&self, pace: Pace, bound: u64) -> u64 {
        let due = bound.min(self.last.saturating_add(pace.stall));
        if pace.rate == 0 || due <= self.start.saturating_add(pace.grace) {
            return due;
        }
        // The average must be strictly below the rate, after the grace.
        let age = u128::from(self.bytes) * 1000 / u128::from(pace.rate) + 1;
        let age = u64::try_from(age).unwrap_or(u64::MAX).max(pace.grace);
        due.min(self.start.saturating_add(age))
    }
}

#[cfg(test)]
mod tests {
    use super::{Cost::*, *};

    #[test]
    fn progress_alarm_reaches_the_first_slow_tick() {
        for pace in [
            Pace {
                stall: 50,
                grace: 0,
                rate: 0,
            },
            Pace {
                stall: 1000,
                grace: 0,
                rate: 3000,
            },
            Pace {
                stall: 1000,
                grace: 50,
                rate: 2000,
            },
        ] {
            let mut progress = Progress::begin(2);
            progress.record(4, 10);
            let due = progress.deadline(pace, u64::MAX);
            assert_eq!(progress.deadline(pace, due - 1), due - 1);
            assert!(!progress.slow(due - 1, pace));
            assert!(progress.slow(due, pace));
        }
    }

    #[test]
    fn separate_bursts_and_fractional_refill() {
        let mut rates = Rates::new();
        for (cost, rate) in [
            (Reset, 64),
            (Local, 64),
            (Ping, 16),
            (Settings, 8),
            (Tiny, 4096),
            (Priority, 256),
        ] {
            for _ in 0..rate {
                rates.pay(cost, 0).unwrap();
            }
            assert_eq!(rates.pay(cost, 0), Err(Error::EnhanceYourCalm));
            for t in 1..1000u64.div_ceil(rate) {
                assert!(rates.pay(cost, t).is_err());
            }
            rates.pay(cost, 1000u64.div_ceil(rate)).unwrap();
            for _ in 0..rate {
                rates.pay(cost, u64::MAX).unwrap();
            }
            assert!(rates.pay(cost, u64::MAX).is_err());
        }
    }
}
