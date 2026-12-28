//! Channels of `ritsu::channel` with and without a limit.
use ritsu_check::{
    check, Call, Dropped, Generate, Kept, Ledger, Line, Payload, Rng, Rule, Spec, Subject,
};
use std::collections::VecDeque;

/// A FIFO that several senders and receivers share.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Queue {
    values: VecDeque<u32>,
    capacity: usize,
    closed: bool,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Send(u32),
    TrySend(u32),
    Recv,
    Many(usize),
    TryRecv,
    Close,
    Len,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ret {
    Batch(Vec<u32>),
    Sent,
    Received(u32),
    Full,
    Empty,
    // The rejected value comes back.
    Rejected(u32),
    Closed,
    Count(usize),
    First(bool),
}

impl Spec for Queue {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Send(value) | Op::TrySend(value) if self.closed => Ret::Rejected(value),
            Op::Send(value) | Op::TrySend(value) if self.values.len() < self.capacity => {
                self.values.push_back(value);
                Ret::Sent
            }
            Op::Send(_) => return None,
            Op::TrySend(_) => Ret::Full,
            Op::Many(limit) => {
                if limit != 0 && self.values.is_empty() && !self.closed {
                    return None;
                }
                Ret::Batch(self.values.drain(..limit.min(self.values.len())).collect())
            }
            Op::Recv | Op::TryRecv => match self.values.pop_front() {
                Some(value) => Ret::Received(value),
                None if self.closed => Ret::Closed,
                None if matches!(op, Op::TryRecv) => Ret::Empty,
                None => return None,
            },
            Op::Close => Ret::First(!std::mem::replace(&mut self.closed, true)),
            Op::Len => Ret::Count(self.values.len()),
        })
    }

    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        // Other readers may have reservations for the suffix.
        if let (Op::Many(limit), Ret::Batch(values)) = (op, seen) {
            if !values.is_empty() && values.len() < *limit && !self.closed {
                return self.step(&Op::Many(values.len()));
            }
        }
        self.step(op)
    }

    // A receive holds one value. A send is woken alone, and tells the next one only when it is done.
    fn kept(&self, op: &Op) -> Kept {
        match op {
            Op::Send(_) => Kept::HoldsAll,
            _ => Kept::HoldsItsShare,
        }
    }
    // A dropped send discards its value and a dropped receive takes nothing.
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }

    fn line(&self, op: &Op) -> Option<Line> {
        let (id, units) = match op {
            Op::Send(_) | Op::TrySend(_) => (0, self.capacity - self.values.len()),
            Op::Many(0) => return None,
            Op::Recv | Op::TryRecv | Op::Many(_) => (1, self.values.len()),
            Op::Close | Op::Len => return None,
        };
        Some(Line {
            id,
            units: if self.closed { usize::MAX } else { units },
            needs: 1,
            rule: Rule::OvertakenOnce,
        })
    }

    fn set_aside(&self, op: &Op) -> Option<Ret> {
        match op {
            Op::TrySend(_) => Some(Ret::Full),
            Op::TryRecv => Some(Ret::Empty),
            _ => None,
        }
    }
}

impl Generate for Queue {
    fn initial(rng: &mut Rng) -> Self {
        Self {
            values: VecDeque::new(),
            // The last one stands for a channel without a limit.
            capacity: [1, 2, 3, usize::MAX][rng.below(4)],
            closed: false,
        }
    }

    fn op(&self, rng: &mut Rng, serial: u32) -> Op {
        match rng.below(40) {
            0..=10 => Op::Send(serial),
            11..=18 => Op::TrySend(serial),
            19..=23 => Op::Many(rng.below(5)),
            24..=29 => Op::Recv,
            30..=37 => Op::TryRecv,
            38 => Op::Len,
            _ => Op::Close,
        }
    }
}

check!(bounded, Queue, lib => {
    use lib::channel::{self, Receiver, Sender, SendError, TryRecvError, TrySendError};

    pub struct Channel {
        sender: Sender<Payload>,
        receiver: Receiver<Payload>,
        ledger: Ledger,
    }

    impl Subject<Queue> for Channel {
        fn new(initial: &Queue, ledger: &Ledger) -> Self {
            let (sender, receiver) = match initial.capacity {
                usize::MAX => channel::unbounded(),
                capacity => channel::bounded(capacity),
            };
            Self { sender, receiver, ledger: ledger.clone() }
        }

        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            // The value exists from the start, even if the future is never polled.
            if let Op::Send(value) = *op {
                let sending = self.sender.send(self.ledger.payload(value));
                return Box::pin(async move {
                    match sending.await {
                        Ok(()) => Ret::Sent,
                        Err(SendError(back)) => Ret::Rejected(back.value),
                    }
                });
            }
            Box::pin(async move {
                match *op {
                    Op::Send(_) => unreachable!("handled above"),
                    Op::TrySend(value) => match self.sender.try_send(self.ledger.payload(value)) {
                        Ok(()) => Ret::Sent,
                        Err(TrySendError::Full(back)) => {
                            assert_eq!(back.value, value);
                            Ret::Full
                        }
                        Err(TrySendError::Closed(back)) => Ret::Rejected(back.value),
                    },
                    Op::Many(limit) => {
                        let mut batch = Vec::new();
                        let n = self.receiver.recv_many(&mut batch, limit).await;
                        assert_eq!(n, batch.len());
                        Ret::Batch(batch.into_iter().map(|v| v.value).collect())
                    }
                    Op::Recv => match self.receiver.recv().await {
                        Ok(got) => Ret::Received(got.value),
                        Err(_) => Ret::Closed,
                    },
                    Op::TryRecv => match self.receiver.try_recv() {
                        Ok(got) => Ret::Received(got.value),
                        Err(TryRecvError::Empty) => Ret::Empty,
                        Err(TryRecvError::Closed) => Ret::Closed,
                    },
                    Op::Close => Ret::First(self.sender.close()),
                    Op::Len => Ret::Count(self.receiver.len()),
                }
            })
        }
    }
} as Channel);
