//! `broadcast` and `watch`. Every client owns one receiver, which its calls borrow.
use ritsu_check::{check, Call, Dropped, Generate, Ledger, Payload, Rng, Spec, Subject, CLIENTS};
use std::{collections::VecDeque, sync::Arc};

/// Takes a receiver for one call and puts it back, also if the call is dropped.
struct Lent<'a, R>(&'a std::sync::Mutex<Option<R>>, Option<R>);
impl<'a, R> Lent<'a, R> {
    fn new(place: &'a std::sync::Mutex<Option<R>>) -> Self {
        let receiver = place.lock().unwrap().take();
        Self(place, receiver)
    }
}
impl<R> Drop for Lent<'_, R> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = self.1.take();
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Send(u32),
    /// Watch only. It does not need a receiver.
    Replace(u32),
    /// Watch only. Adds to the present value.
    Modify(u32),
    Receive(usize),
    /// `try_recv` of a broadcast, `latest` of a watch.
    Look(usize),
    Subscribe(usize),
    Leave(usize),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Reached(usize),
    Replaced(u32),
    Rejected(u32),
    Received(u32),
    Lagged(u64),
    Empty,
    Closed,
    First(bool),
    Done,
    NoReceiver,
}

fn random_op(rng: &mut Rng, serial: u32, client: usize) -> Op {
    match rng.below(40) {
        0..=13 => Op::Send(serial),
        14 => Op::Replace(serial),
        15 | 16 => Op::Modify(serial + 1),
        17..=30 => Op::Receive(client),
        31..=34 => Op::Look(client),
        35 | 36 => Op::Subscribe(client),
        37 | 38 => Op::Leave(client),
        _ => Op::Close,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Broadcast {
    capacity: usize,
    history: VecDeque<u32>,
    sent: u64,
    // Values that each receiver has passed.
    seen: [Option<u64>; CLIENTS],
    closed: bool,
}

impl Spec for Broadcast {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        let receivers = self.seen.iter().flatten().count();
        Some(match *op {
            Op::Send(value) | Op::Replace(value) | Op::Modify(value)
                if self.closed || receivers == 0 =>
            {
                Ret::Rejected(value)
            }
            Op::Send(value) | Op::Replace(value) | Op::Modify(value) => {
                self.history.push_back(value);
                if self.history.len() > self.capacity {
                    self.history.pop_front();
                }
                self.sent += 1;
                Ret::Reached(receivers)
            }
            Op::Receive(client) | Op::Look(client) => {
                let Some(seen) = &mut self.seen[client] else {
                    return Some(Ret::NoReceiver);
                };
                let oldest = self.sent - self.history.len() as u64;
                if *seen < oldest {
                    let missed = oldest - *seen;
                    *seen = oldest;
                    Ret::Lagged(missed)
                } else if *seen < self.sent {
                    *seen += 1;
                    Ret::Received(self.history[(*seen - oldest) as usize - 1])
                } else if self.closed {
                    Ret::Closed
                } else if matches!(op, Op::Look(_)) {
                    Ret::Empty
                } else {
                    return None;
                }
            }
            Op::Subscribe(client) => {
                // A client that has a receiver keeps it.
                self.seen[client].get_or_insert(self.sent);
                Ret::Done
            }
            Op::Leave(client) => {
                self.seen[client] = None;
                Ret::Done
            }
            Op::Close => Ret::First(!std::mem::replace(&mut self.closed, true)),
        })
    }

    // A dropped receive leaves the position unchanged.
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Broadcast {
    fn initial(rng: &mut Rng) -> Self {
        let mut seen = [None; CLIENTS];
        seen[0] = Some(0);
        seen[1] = Some(0);
        Self {
            capacity: 1 + rng.below(3),
            history: VecDeque::new(),
            sent: 0,
            seen,
            closed: false,
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> Op {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
        random_op(rng, serial, client)
    }
}

check!(broadcast, Broadcast, lib => {
    use lib::channel::broadcast::{channel, Receiver, RecvError, Sender, TryRecvError};

    pub struct Real {
        sender: Sender<Payload>,
        receivers: [std::sync::Mutex<Option<Receiver<Payload>>>; CLIENTS],
        ledger: Ledger,
    }

    impl Subject<Broadcast> for Real {
        fn new(initial: &Broadcast, ledger: &Ledger) -> Self {
            let (sender, first) = channel(initial.capacity);
            let receivers = [const { std::sync::Mutex::new(None) }; CLIENTS];
            *receivers[1].lock().unwrap() = Some(first.clone());
            *receivers[0].lock().unwrap() = Some(first);
            Self { sender, receivers, ledger: ledger.clone() }
        }

        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Send(value) | Op::Replace(value) | Op::Modify(value) => {
                        match self.sender.send(self.ledger.payload(value)) {
                            Ok(count) => Ret::Reached(count),
                            Err(back) => Ret::Rejected(back.0.value),
                        }
                    }
                    Op::Receive(client) => {
                        let mut lent = Lent::new(&self.receivers[client]);
                        let Some(receiver) = &mut lent.1 else { return Ret::NoReceiver };
                        match receiver.recv().await {
                            Ok(value) => Ret::Received(value.value),
                            Err(RecvError::Lagged(missed)) => Ret::Lagged(missed),
                            Err(RecvError::Closed) => Ret::Closed,
                        }
                    }
                    Op::Look(client) => {
                        let mut lent = Lent::new(&self.receivers[client]);
                        let Some(receiver) = &mut lent.1 else { return Ret::NoReceiver };
                        match receiver.try_recv() {
                            Ok(value) => Ret::Received(value.value),
                            Err(TryRecvError::Lagged(missed)) => Ret::Lagged(missed),
                            Err(TryRecvError::Closed) => Ret::Closed,
                            Err(TryRecvError::Empty) => Ret::Empty,
                        }
                    }
                    Op::Subscribe(client) => {
                        let mut place = Lent::new(&self.receivers[client]);
                        if place.1.is_none() {
                            place.1 = Some(self.sender.subscribe());
                        }
                        Ret::Done
                    }
                    Op::Leave(client) => {
                        let receiver = self.receivers[client].lock().unwrap().take();
                        drop(receiver);
                        Ret::Done
                    }
                    Op::Close => Ret::First(self.sender.close()),
                }
            })
        }
    }
} as Real);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Watch {
    value: u32,
    version: u64,
    seen: [Option<u64>; CLIENTS],
    closed: bool,
}
const FIRST: u32 = 1_000;

impl Spec for Watch {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        let receivers = self.seen.iter().flatten().count();
        Some(match *op {
            Op::Send(value) if self.closed || receivers == 0 => Ret::Rejected(value),
            Op::Replace(value) if self.closed => Ret::Rejected(value),
            Op::Modify(_) if self.closed => Ret::Closed,
            // No update of another call gets lost in between.
            Op::Modify(more) => {
                (self.value, self.version) = (self.value + FIRST * more, self.version + 1);
                Ret::Done
            }
            Op::Send(value) => {
                (self.value, self.version) = (value, self.version + 1);
                Ret::Reached(receivers)
            }
            Op::Replace(value) => {
                self.version += 1;
                Ret::Replaced(std::mem::replace(&mut self.value, value))
            }
            Op::Receive(client) => match &mut self.seen[client] {
                None => Ret::NoReceiver,
                Some(seen) if *seen < self.version => {
                    *seen = self.version;
                    Ret::Received(self.value)
                }
                Some(_) if self.closed => Ret::Closed,
                Some(_) => return None,
            },
            // This does not mark the value as seen.
            Op::Look(client) if self.seen[client].is_some() => Ret::Received(self.value),
            Op::Look(_) => Ret::NoReceiver,
            Op::Subscribe(client) => {
                self.seen[client].get_or_insert(self.version);
                Ret::Done
            }
            Op::Leave(client) => {
                self.seen[client] = None;
                Ret::Done
            }
            Op::Close => Ret::First(!std::mem::replace(&mut self.closed, true)),
        })
    }

    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Watch {
    fn initial(_: &mut Rng) -> Self {
        let mut seen = [None; CLIENTS];
        seen[0] = Some(0);
        seen[1] = Some(0);
        Self {
            value: FIRST,
            version: 0,
            seen,
            closed: false,
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> Op {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
        random_op(rng, serial, client)
    }
}

check!(watch, Watch, lib => {
    use lib::channel::watch::{channel, Receiver, Sender};

    pub struct Real {
        sender: Sender<Payload>,
        receivers: [std::sync::Mutex<Option<Receiver<Payload>>>; CLIENTS],
        ledger: Ledger,
    }

    impl Subject<Watch> for Real {
        fn new(_: &Watch, ledger: &Ledger) -> Self {
            let (sender, first) = channel(ledger.payload(FIRST));
            let receivers = [const { std::sync::Mutex::new(None) }; CLIENTS];
            *receivers[1].lock().unwrap() = Some(first.clone());
            *receivers[0].lock().unwrap() = Some(first);
            Self { sender, receivers, ledger: ledger.clone() }
        }

        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                let seen = |value: Arc<Payload>| Ret::Received(value.value);
                match *op {
                    Op::Send(value) => match self.sender.send(self.ledger.payload(value)) {
                        Ok(count) => Ret::Reached(count),
                        Err(back) => Ret::Rejected(back.0.value),
                    },
                    Op::Replace(value) => {
                        match self.sender.send_replace(self.ledger.payload(value)) {
                            Ok(old) => Ret::Replaced(old.value),
                            Err(back) => Ret::Rejected(back.0.value),
                        }
                    }
                    Op::Modify(more) => {
                        if self.sender.send_modify(|value| value.value += FIRST * more) {
                            Ret::Done
                        } else {
                            Ret::Closed
                        }
                    }
                    Op::Receive(client) => {
                        let mut lent = Lent::new(&self.receivers[client]);
                        let Some(receiver) = &mut lent.1 else { return Ret::NoReceiver };
                        receiver.changed().await.map_or(Ret::Closed, seen)
                    }
                    Op::Look(client) => {
                        let lent = Lent::new(&self.receivers[client]);
                        lent.1.as_ref().map_or(Ret::NoReceiver, |r| seen(r.latest()))
                    }
                    Op::Subscribe(client) => {
                        let mut place = Lent::new(&self.receivers[client]);
                        if place.1.is_none() {
                            place.1 = Some(self.sender.subscribe());
                        }
                        Ret::Done
                    }
                    Op::Leave(client) => {
                        let receiver = self.receivers[client].lock().unwrap().take();
                        drop(receiver);
                        Ret::Done
                    }
                    Op::Close => Ret::First(self.sender.close()),
                }
            })
        }
    }
} as Real);
