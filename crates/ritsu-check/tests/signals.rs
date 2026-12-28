//! `Notify` with its nonblocking form `AutoResetEvent`, and `CancellationToken`.
use ritsu_check::{
    check, Call, Change, Dropped, Generate, Kept, Ledger, Line, Rng, Rule, Spec, Subject,
};

/// Signals on their way to waiting calls, and at most one stored beyond that.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Signal {
    signals: usize,
    waiting: usize,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Wait,
    TryWait,
    Set,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Taken,
    Nothing,
    Done,
}

impl Spec for Signal {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        match op {
            Op::Set => {
                // One for each waiting call and one to store. More merge.
                self.signals = (self.signals + 1).min(self.waiting + 1);
                Some(Ret::Done)
            }
            _ if self.signals > 0 => {
                self.signals -= 1;
                Some(Ret::Taken)
            }
            Op::TryWait => Some(Ret::Nothing),
            Op::Wait => None,
        }
    }

    fn kept(&self, _: &Op) -> Kept {
        Kept::HoldsItsShare
    }
    // The signal of a dropped wait passes on or merges with a stored one.
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }

    fn line(&self, op: &Op) -> Option<Line> {
        (!matches!(op, Op::Set)).then_some(Line {
            id: 0,
            units: self.signals,
            needs: 1,
            rule: Rule::Fifo,
        })
    }

    fn set_aside(&self, op: &Op) -> Option<Ret> {
        matches!(op, Op::TryWait).then_some(Ret::Nothing)
    }

    fn waiting(&mut self, change: Change, _: &Op, calls: usize) -> bool {
        // Nobody waits while a signal is stored.
        let stored = self.signals > self.waiting;
        self.waiting = calls;
        self.signals = self.signals.min(calls + 1);
        change != Change::Joined || !stored
    }
}

impl Generate for Signal {
    fn initial(rng: &mut Rng) -> Self {
        Self {
            signals: rng.below(2),
            waiting: 0,
        }
    }
    fn op(&self, rng: &mut Rng, _: u32) -> Op {
        match rng.below(10) {
            0..=4 => Op::Wait,
            5 => Op::TryWait,
            _ => Op::Set,
        }
    }
}

check!(notify, Signal, lib => {
    pub struct Real(lib::sync::AutoResetEvent);
    impl Subject<Signal> for Real {
        fn new(initial: &Signal, _: &Ledger) -> Self {
            Self(lib::sync::AutoResetEvent::new(initial.signals > 0))
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match op {
                    Op::Wait => {
                        self.0.wait().await;
                        Ret::Taken
                    }
                    Op::TryWait if self.0.try_wait() => Ret::Taken,
                    Op::TryWait => Ret::Nothing,
                    Op::Set => {
                        self.0.set();
                        Ret::Done
                    }
                }
            })
        }
    }
} as Real);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Token(bool);

#[derive(Clone, Copy, Debug)]
enum TokenOp {
    Cancel,
    IsCancelled,
    Cancelled,
}

impl Spec for Token {
    type Op = TokenOp;
    type Ret = bool;
    fn step(&mut self, op: &TokenOp) -> Option<bool> {
        match op {
            // Only the first call raises it.
            TokenOp::Cancel => Some(!std::mem::replace(&mut self.0, true)),
            TokenOp::IsCancelled => Some(self.0),
            TokenOp::Cancelled => self.0.then_some(true),
        }
    }
    fn dropped(&self, _: &TokenOp) -> Dropped {
        Dropped::NoEffect
    }
    // One atomic load.
    fn may_be_stale(&self, op: &TokenOp) -> bool {
        matches!(op, TokenOp::IsCancelled)
    }
}

impl Generate for Token {
    fn initial(_: &mut Rng) -> Self {
        Self(false)
    }
    fn op(&self, rng: &mut Rng, _: u32) -> TokenOp {
        match rng.below(12) {
            0 | 1 => TokenOp::Cancel,
            2 | 3 => TokenOp::IsCancelled,
            _ => TokenOp::Cancelled,
        }
    }
}

check!(token, Token, lib => {
    pub struct Real(lib::sync::CancellationToken);
    impl Subject<Token> for Real {
        fn new(_: &Token, _: &Ledger) -> Self {
            Self(lib::sync::CancellationToken::new())
        }
        fn start<'a>(&'a self, op: &'a TokenOp) -> Call<'a, bool> {
            Box::pin(async move {
                match op {
                    TokenOp::Cancel => self.0.cancel(),
                    TokenOp::IsCancelled => self.0.is_cancelled(),
                    TokenOp::Cancelled => {
                        self.0.cancelled().await;
                        true
                    }
                }
            })
        }
    }
} as Real);
