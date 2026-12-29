use super::Error;

// Milli-tokens, so a series of sub-token intervals never loses a refill.
struct Bucket {
    rate: u32,
    tokens: u32,
    at: u64,
}

impl Bucket {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            tokens: rate * 1000,
            at: 0,
        }
    }

    fn take(&mut self, now: u64) -> Result<(), Error> {
        let elapsed = (now - self.at).min(1000) as u32;
        self.at = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(1000 * self.rate);
        self.tokens = self
            .tokens
            .checked_sub(1000)
            .ok_or(Error::EnhanceYourCalm)?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Cost {
    Reset,
    Local,
    Ping,
    Settings,
    Tiny,
    Priority,
}

pub(super) struct Rates([Bucket; 6]);

impl Rates {
    pub fn new() -> Self {
        Self([64, 64, 16, 8, 4096, 256].map(Bucket::new))
    }

    pub fn pay(&mut self, cost: Cost, now: u64) -> Result<(), Error> {
        self.0[cost as usize].take(now)
    }
}

// One continuous interval of demand. Only real progress counts, not wakeups
// or WINDOW_UPDATEs. Test the rate over the interval after a 30 second grace.
#[derive(Default)]
pub(super) struct Progress {
    start: u64,
    last: u64,
    bytes: u64,
}

impl Progress {
    pub fn begin(now: u64) -> Self {
        Self {
            start: now,
            last: now,
            bytes: 0,
        }
    }

    pub fn record(&mut self, now: u64, n: u32) {
        if n != 0 {
            self.bytes = self.bytes.saturating_add(n as u64);
            self.last = now;
        }
    }

    pub fn slow(&self, now: u64) -> bool {
        let age = now - self.start;
        now - self.last >= 30_000
            || (age >= 30_000 && self.bytes as u128 * 1000 < age as u128 * 240)
    }
}

#[cfg(test)]
mod tests {
    use super::{Cost::*, *};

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
