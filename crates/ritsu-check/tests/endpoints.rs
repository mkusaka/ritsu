//! The channel closes with the last endpoint of a side, and receivers can block.
//! See channel.rs for calls that share both endpoints.
use ritsu_check::{
    check, Call, Dropped, Effort, Generate, Kept, Ledger, Line, Payload, Rng, Rule, Spec, Subject,
    CLIENTS,
};
use std::{collections::VecDeque, sync::Mutex};

// Clients with an even number own a sender, the others a receiver.
fn sends(client: usize) -> bool {
    client.is_multiple_of(2)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Sides {
    values: VecDeque<u32>,
    capacity: usize,
    closed: bool,
    // Endpoints that still exist.
    present: [bool; CLIENTS],
    clients: usize,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Send(usize, u32),
    TrySend(usize, u32),
    Recv(usize),
    Many(usize, usize),
    TryRecv(usize),
    RecvBlocking(usize),
    RecvBatchBlocking(usize),
    /// Shows whether the last receiver took the queued values with it.
    Len(usize),
    Leave(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ret {
    Sent,
    Full,
    Rejected(u32),
    Received(u32),
    Batch(Vec<u32>),
    Empty,
    Closed,
    Left,
    Count(usize),
    NoEndpoint,
}

impl Op {
    fn client(&self) -> usize {
        match *self {
            Op::Send(client, _) | Op::TrySend(client, _) => client,
            Op::Many(client, _)
            | Op::Recv(client)
            | Op::TryRecv(client)
            | Op::RecvBlocking(client) => client,
            Op::RecvBatchBlocking(client) | Op::Len(client) | Op::Leave(client) => client,
        }
    }
}

impl Spec for Sides {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        if !self.present[op.client()] {
            return Some(Ret::NoEndpoint);
        }
        Some(match *op {
            Op::Send(_, value) | Op::TrySend(_, value) if self.closed => Ret::Rejected(value),
            Op::Send(_, value) | Op::TrySend(_, value) if self.values.len() < self.capacity => {
                self.values.push_back(value);
                Ret::Sent
            }
            Op::Send(..) => return None,
            Op::TrySend(..) => Ret::Full,
            Op::Many(_, limit) => {
                if limit != 0 && self.values.is_empty() && !self.closed {
                    return None;
                }
                Ret::Batch(self.values.drain(..limit.min(self.values.len())).collect())
            }
            Op::RecvBatchBlocking(_) if !self.values.is_empty() => {
                Ret::Batch(self.values.drain(..).collect())
            }
            Op::Len(_) => Ret::Count(self.values.len()),
            Op::Leave(client) => {
                self.present[client] = false;
                let same = (0..CLIENTS).filter(|&other| sends(other) == sends(client));
                if !same.into_iter().any(|other| self.present[other]) {
                    self.closed = true;
                    if !sends(client) {
                        // Nobody can read them any more.
                        self.values.clear();
                    }
                }
                Ret::Left
            }
            _ => match self.values.pop_front() {
                Some(value) => Ret::Received(value),
                None if self.closed => Ret::Closed,
                None if matches!(op, Op::TryRecv(_)) => Ret::Empty,
                None => return None,
            },
        })
    }

    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        if let (Op::Many(client, limit), Ret::Batch(values)) = (op, seen) {
            if !values.is_empty() && values.len() < *limit && !self.closed {
                return self.step(&Op::Many(*client, values.len()));
            }
        }
        self.step(op)
    }

    // A receive holds one value. A send is woken alone, and tells the next one only when it is done.
    fn kept(&self, op: &Op) -> Kept {
        match op {
            Op::Send(..) => Kept::HoldsAll,
            _ => Kept::HoldsItsShare,
        }
    }
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }

    fn line(&self, op: &Op) -> Option<Line> {
        let (id, units) = match op {
            Op::Send(..) | Op::TrySend(..) => (0, self.capacity - self.values.len()),
            Op::Many(_, 0) => return None,
            Op::Many(..) | Op::Recv(_) | Op::TryRecv(_) | Op::RecvBlocking(_) => {
                (1, self.values.len())
            }
            // "Takes the whole queue regardless."
            Op::RecvBatchBlocking(_) | Op::Len(_) | Op::Leave(_) => return None,
        };
        let over = self.closed || !self.present[op.client()];
        Some(Line {
            id,
            units: if over { usize::MAX } else { units },
            needs: 1,
            rule: Rule::OvertakenOnce,
        })
    }

    fn set_aside(&self, op: &Op) -> Option<Ret> {
        match op {
            Op::TrySend(..) => Some(Ret::Full),
            Op::TryRecv(_) => Some(Ret::Empty),
            _ => None,
        }
    }
}

impl Sides {
    fn sides(&self) -> &Sides {
        self
    }

    fn random(rng: &mut Rng, clients: usize) -> Self {
        Self {
            values: VecDeque::new(),
            capacity: 1 + rng.below(3),
            closed: false,
            present: std::array::from_fn(|client| client < clients),
            clients,
        }
    }

    fn calm_op(rng: &mut Rng, serial: u32, client: usize) -> Op {
        match (sends(client), rng.below(20)) {
            (_, 0) => Op::Leave(client),
            (_, 1) => Op::Len(client),
            (true, 2..=7) => Op::TrySend(client, serial),
            (true, _) => Op::Send(client, serial),
            (false, 2..=7) => Op::TryRecv(client),
            (false, 8..=12) => Op::Many(client, rng.below(5)),
            (false, _) => Op::Recv(client),
        }
    }
}

impl Generate for Sides {
    fn initial(rng: &mut Rng) -> Self {
        Self::random(rng, 5)
    }
    fn op(&self, _: &mut Rng, _: u32) -> Op {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
        Self::calm_op(rng, serial, client)
    }
}

/// The same behavior with calls that block. The last call of each client gives up
/// its endpoint, so every run comes to an end unless a wake is lost.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Blocking(Sides);

impl Blocking {
    fn sides(&self) -> &Sides {
        &self.0
    }
}

impl Spec for Blocking {
    type Op = Op;
    type Ret = Ret;
    fn step(&mut self, op: &Op) -> Option<Ret> {
        self.0.step(op)
    }
    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        self.0.resolve(op, seen)
    }
    fn kept(&self, op: &Op) -> Kept {
        self.0.kept(op)
    }
    fn dropped(&self, op: &Op) -> Dropped {
        self.0.dropped(op)
    }
    fn line(&self, op: &Op) -> Option<Line> {
        self.0.line(op)
    }
    fn set_aside(&self, op: &Op) -> Option<Ret> {
        self.0.set_aside(op)
    }
}

impl Generate for Blocking {
    fn initial(rng: &mut Rng) -> Self {
        // Loom sees all orders of two clients only.
        let clients = 2 + rng.below(3);
        Self(Sides::random(rng, clients))
    }
    fn op(&self, _: &mut Rng, _: u32) -> Op {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
        match (sends(client), rng.below(4)) {
            (false, 0 | 1) => Op::RecvBlocking(client),
            (false, 2) => Op::RecvBatchBlocking(client),
            _ => Sides::calm_op(rng, serial, client),
        }
    }
    fn clients(&self) -> usize {
        self.0.clients
    }
    fn last(&self, client: usize) -> Option<Op> {
        Some(Op::Leave(client))
    }
}

// Blocking calls cannot take turns on one thread.
const BLOCKING: Effort = Effort {
    sequences: (0, 0),
    wakers_block: false,
    // Four threads have too many orders to see all of them.
    loom: (20, 1_000),
    loom_sizes: [(2, 1), (3, 1)],
    size: (4, 4),
    ..Effort::PUSH
};

/// Takes an endpoint for one call and puts it back, also if the call is dropped.
struct Lent<'a, E>(&'a Mutex<Option<E>>, Option<E>);
impl<'a, E> Lent<'a, E> {
    fn new(place: &'a Mutex<Option<E>>) -> Self {
        let endpoint = place.lock().unwrap().take();
        Self(place, endpoint)
    }
}
impl<E> Drop for Lent<'_, E> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = self.1.take();
    }
}

macro_rules! real {
    ($name:ident, $spec:ident, $module:ident, $effort:expr) => {
        check!($name, $spec, lib => {
            #[allow(unused_imports)]
            use lib::channel::{self as mpmc, mpsc, spsc, SendError, TryRecvError, TrySendError};
            use self::$module::{bounded, Receiver, Sender};

            pub struct Real {
                senders: [Mutex<Option<Sender<Payload>>>; CLIENTS],
                receivers: [Mutex<Option<Receiver<Payload>>>; CLIENTS],
                ledger: Ledger,
            }

            impl Subject<$spec> for Real {
                fn new(initial: &$spec, ledger: &Ledger) -> Self {
                    let sides: &Sides = initial.sides();
                    let (sender, receiver) = bounded(sides.capacity);
                    let clients = 0..sides.clients;
                    let senders = clients.clone().filter(|&client| sends(client));
                    let receivers = clients.filter(|&client| !sends(client));
                    let own = [const { Mutex::new(None) }; CLIENTS];
                    real!(@share $module sender, senders, own);
                    let read = [const { Mutex::new(None) }; CLIENTS];
                    real!(@share_receiver $module receiver, receivers, read);
                    Self { senders: own, receivers: read, ledger: ledger.clone() }
                }

                fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
                    Box::pin(async move {
                        let client = op.client();
                        if let Op::Leave(_) = op {
                            let sender = self.senders[client].lock().unwrap().take();
                            let receiver = self.receivers[client].lock().unwrap().take();
                            let left = sender.is_some() || receiver.is_some();
                            drop((sender, receiver));
                            return if left { Ret::Left } else { Ret::NoEndpoint };
                        }
                        if let (Op::Len(_), true) = (op, sends(client)) {
                            let lent = Lent::new(&self.senders[client]);
                            return lent.1.as_ref().map_or(Ret::NoEndpoint, |s| Ret::Count(s.len()));
                        }
                        if let Op::Send(_, value) | Op::TrySend(_, value) = *op {
                            let mut lent = Lent::new(&self.senders[client]);
                            let Some(sender) = &mut lent.1 else { return Ret::NoEndpoint };
                            let payload = self.ledger.payload(value);
                            if matches!(op, Op::Send(..)) {
                                return match sender.send(payload).await {
                                    Ok(()) => Ret::Sent,
                                    Err(SendError(back)) => Ret::Rejected(back.value),
                                };
                            }
                            return match sender.try_send(payload) {
                                Ok(()) => Ret::Sent,
                                Err(TrySendError::Full(_)) => Ret::Full,
                                Err(TrySendError::Closed(back)) => Ret::Rejected(back.value),
                            };
                        }
                        let mut lent = Lent::new(&self.receivers[client]);
                        let Some(receiver) = &mut lent.1 else { return Ret::NoEndpoint };
                        let got = |value: Payload| Ret::Received(value.value);
                        match op {
                            Op::Len(_) => Ret::Count(receiver.len()),
                            Op::Many(_, limit) => {
                                let mut batch = Vec::new();
                                let n = receiver.recv_many(&mut batch, *limit).await;
                                assert_eq!(n, batch.len());
                                Ret::Batch(batch.into_iter().map(|v| v.value).collect())
                            }
                            Op::Recv(_) => receiver.recv().await.map_or(Ret::Closed, got),
                            Op::RecvBlocking(_) => receiver.recv_blocking().map_or(Ret::Closed, got),
                            Op::RecvBatchBlocking(_) => {
                                let mut batch = VecDeque::new();
                                match receiver.recv_batch_blocking(&mut batch) {
                                    Ok(()) => Ret::Batch(batch.iter().map(|v| v.value).collect()),
                                    Err(_) => Ret::Closed,
                                }
                            }
                            _ => match receiver.try_recv() {
                                Ok(value) => got(value),
                                Err(TryRecvError::Empty) => Ret::Empty,
                                Err(TryRecvError::Closed) => Ret::Closed,
                            },
                        }
                    })
                }
            }
        } as Real, $effort);
    };
    // An endpoint that cannot be cloned belongs to one client.
    (@share spsc $end:ident, $clients:ident, $places:ident) => {
        real!(@one $end, $clients, $places)
    };
    (@share $module:ident $end:ident, $clients:ident, $places:ident) => {
        real!(@all $end, $clients, $places)
    };
    (@share_receiver mpmc $end:ident, $clients:ident, $places:ident) => {
        real!(@all $end, $clients, $places)
    };
    (@share_receiver $module:ident $end:ident, $clients:ident, $places:ident) => {
        real!(@one $end, $clients, $places)
    };
    (@all $end:ident, $clients:ident, $places:ident) => {
        for client in $clients {
            *$places[client].lock().unwrap() = Some($end.clone());
        }
        drop($end);
    };
    (@one $end:ident, $clients:ident, $places:ident) => {
        let clients: Vec<_> = $clients.collect();
        assert_eq!(clients.len(), 1, "one owner");
        *$places[clients[0]].lock().unwrap() = Some($end);
    };
}
real!(sides, Sides, mpmc, Effort::PUSH);
real!(blocking, Blocking, mpmc, BLOCKING);

// The same behavior with fewer clients, for endpoints that cannot be cloned.
macro_rules! variant {
    ($spec:ident, $clients:literal) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        struct $spec(Sides);
        impl $spec {
            fn sides(&self) -> &Sides {
                &self.0
            }
        }
        impl Spec for $spec {
            type Op = Op;
            type Ret = Ret;
            fn step(&mut self, op: &Op) -> Option<Ret> {
                self.0.step(op)
            }
            fn kept(&self, op: &Op) -> Kept {
                self.0.kept(op)
            }
            fn dropped(&self, op: &Op) -> Dropped {
                self.0.dropped(op)
            }
            fn line(&self, op: &Op) -> Option<Line> {
                self.0.line(op)
            }
            fn set_aside(&self, op: &Op) -> Option<Ret> {
                self.0.set_aside(op)
            }
        }
        impl Generate for $spec {
            fn initial(rng: &mut Rng) -> Self {
                Self(Sides::random(rng, $clients))
            }
            fn op(&self, _: &mut Rng, _: u32) -> Op {
                unreachable!("every call belongs to a client")
            }
            fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
                Sides::calm_op(rng, serial, client)
            }
        }
    };
}
variant!(SingleReceiver, 3);
variant!(SinglePair, 2);
const FEW: Effort = Effort {
    size: (3, 7),
    ..Effort::PUSH
};
real!(mpsc, SingleReceiver, mpsc, FEW);
real!(spsc, SinglePair, spsc, FEW);
