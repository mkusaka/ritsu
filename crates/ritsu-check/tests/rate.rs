//! `RateLimiter` on a virtual clock. Moving the clock is a call like any other.
use ritsu_check::{
    check, Call, Change, Dropped, Effort, Generate, Ledger, Line, Rng, Rule, Spec, Subject,
};
use std::collections::BTreeMap;

/// The state is the time at which the bucket is full again. A request for some tokens
/// moves it back by as many periods. It can have them once it is at most one full
/// bucket ahead of the clock.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Bucket {
    capacity: u64,
    period: u64,
    now: u64,
    full_at: u64,
    // When each waiting call arrived. A bucket that was full then did not gain more.
    arrivals: BTreeMap<u32, u64>,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    /// The number of the call, and of the tokens.
    Acquire(u32, u64),
    TryAcquire(u64),
    Advance(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Taken,
    RetryAfter(u64),
    Queued,
    Advanced,
}

impl Bucket {
    // The bucket after this request, or how long that is too early.
    fn take(&self, tokens: u64, arrival: u64) -> Result<u64, u64> {
        let full_at = self.full_at.max(arrival) + tokens * self.period;
        match full_at.checked_sub(self.now + self.capacity * self.period) {
            None | Some(0) => Ok(full_at),
            Some(early) => Err(early),
        }
    }
    fn arrival(&self, id: u32) -> u64 {
        *self.arrivals.get(&id).unwrap_or(&self.now)
    }
}

impl Spec for Bucket {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Acquire(id, tokens) => {
                self.full_at = self.take(tokens, self.arrival(id)).ok()?;
                Ret::Taken
            }
            Op::TryAcquire(tokens) => match self.take(tokens, self.now) {
                Ok(full_at) => {
                    self.full_at = full_at;
                    Ret::Taken
                }
                Err(early) => Ret::RetryAfter(early),
            },
            Op::Advance(ticks) => {
                self.now += ticks;
                Ret::Advanced
            }
        })
    }

    // The clock is read before the lock. A call that is held up in between reports a
    // delay from that earlier time, which is too long and still enough.
    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        if let (Op::TryAcquire(tokens), Ret::RetryAfter(delay)) = (op, seen) {
            let due = self.full_at + tokens * self.period;
            let due = due.saturating_sub(self.capacity * self.period);
            if (due.saturating_sub(self.now).max(1)..=due).contains(delay) {
                return Some(*seen);
            }
        }
        self.step(op)
    }

    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }

    fn line(&self, op: &Op) -> Option<Line> {
        let ready = match *op {
            Op::Acquire(id, tokens) => self.take(tokens, self.arrival(id)).is_ok(),
            Op::TryAcquire(_) => true,
            Op::Advance(_) => return None,
        };
        Some(Line {
            id: 0,
            units: if ready { usize::MAX } else { 0 },
            needs: 1,
            // A large request at the front is not overtaken by smaller ones.
            rule: Rule::FifoAlone,
        })
    }

    fn set_aside(&self, op: &Op) -> Option<Ret> {
        matches!(op, Op::TryAcquire(_)).then_some(Ret::Queued)
    }

    fn waiting(&mut self, change: Change, op: &Op, _: usize) -> bool {
        let Op::Acquire(id, _) = op else { return true };
        if change == Change::Joined {
            self.arrivals.insert(*id, self.now);
        } else {
            self.arrivals.remove(id);
        }
        true
    }
}

impl Generate for Bucket {
    fn initial(rng: &mut Rng) -> Self {
        Self {
            capacity: 1 + rng.below(3) as u64,
            period: 1 + rng.below(3) as u64,
            now: 0,
            full_at: 0,
            arrivals: BTreeMap::new(),
        }
    }
    fn op(&self, rng: &mut Rng, serial: u32) -> Op {
        let tokens = 1 + rng.below(self.capacity as usize) as u64;
        match rng.below(10) {
            0..=4 => Op::Acquire(serial, tokens),
            5 | 6 => Op::TryAcquire(tokens),
            _ => Op::Advance(1 + rng.below(5) as u64),
        }
    }
}

// Every order of the clock and the calls is another state, so few calls at once.
const EFFORT: Effort = Effort {
    size: (4, 3),
    ..Effort::PUSH
};

check!(rate, Bucket, lib => {
    use lib::{sim::Clock, time::{Limited, RateLimiter}};
    use std::time::Duration;

    pub struct Real {
        limiter: RateLimiter<Clock>,
        clock: Clock,
    }
    impl Subject<Bucket> for Real {
        fn new(initial: &Bucket, _: &Ledger) -> Self {
            let clock = Clock::default();
            let capacity = (initial.capacity as u32).try_into().unwrap();
            let period = Duration::from_nanos(initial.period);
            let limiter = RateLimiter::with_clock(clock.clone(), capacity, period);
            Self { limiter, clock }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Acquire(_, tokens) => {
                        self.limiter.acquire(tokens as u32).await.expect("within the capacity");
                        Ret::Taken
                    }
                    Op::TryAcquire(tokens) => match self.limiter.try_acquire(tokens as u32) {
                        Ok(()) => Ret::Taken,
                        Err(Limited::RetryAfter(delay)) => Ret::RetryAfter(delay.as_nanos() as u64),
                        Err(Limited::Queued) => Ret::Queued,
                        Err(Limited::ExceedsCapacity) => unreachable!("within the capacity"),
                    },
                    Op::Advance(ticks) => {
                        self.clock.advance(ticks);
                        Ret::Advanced
                    }
                }
            })
        }
    }
} as Real, EFFORT);
