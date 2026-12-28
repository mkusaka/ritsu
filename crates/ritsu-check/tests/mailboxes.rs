//! `ritsu::internal::mailbox` and `ritsu::channel::actor`. Client 0 owns the only receiver.
use ritsu_check::{
    check, Call, Dropped, Generate, Kept, Ledger, Line, Payload, Rng, Rule, Spec, Subject, CLIENTS,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
};

/// Takes a part for one call and puts it back, also if the call is dropped.
struct Lent<'a, E>(&'a Mutex<Option<E>>, Option<E>);
impl<'a, E> Lent<'a, E> {
    fn new(place: &'a Mutex<Option<E>>) -> Self {
        let part = place.lock().unwrap().take();
        Self(place, part)
    }
}
impl<E> Drop for Lent<'_, E> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = self.1.take();
    }
}

/// A FIFO with a fixed size. Waiting senders race.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Slots {
    values: VecDeque<u32>,
    closed: bool,
    receiver: bool,
}
const CAPACITY: usize = 7;

#[derive(Clone, Copy, Debug)]
enum Op {
    Send(u32),
    TrySend(u32),
    Recv,
    TryRecv,
    Close,
    DropReceiver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Sent,
    Full,
    Rejected(u32),
    Received(u32),
    Empty,
    Closed,
    First(bool),
    Done,
}

impl Spec for Slots {
    type Op = Op;
    type Ret = Ret;
    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Send(value) | Op::TrySend(value) if self.closed => Ret::Rejected(value),
            Op::Send(value) | Op::TrySend(value) if self.values.len() < CAPACITY => {
                self.values.push_back(value);
                Ret::Sent
            }
            Op::Send(_) => return None,
            Op::TrySend(_) => Ret::Full,
            // Calls of a client that gave its receiver up.
            _ if !self.receiver => Ret::Done,
            Op::Recv | Op::TryRecv => match self.values.pop_front() {
                Some(value) => Ret::Received(value),
                None if self.closed => Ret::Closed,
                None if matches!(op, Op::TryRecv) => Ret::Empty,
                None => return None,
            },
            Op::Close => Ret::First(!std::mem::replace(&mut self.closed, true)),
            Op::DropReceiver => {
                (self.closed, self.receiver) = (true, false);
                self.values.clear();
                Ret::Done
            }
        })
    }
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Slots {
    fn initial(_: &mut Rng) -> Self {
        Self {
            values: VecDeque::new(),
            closed: false,
            receiver: true,
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> Op {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
        match (client, rng.below(30)) {
            (0, 0) => Op::Close,
            (0, 1) => Op::DropReceiver,
            (0, 2..=9) => Op::TryRecv,
            (0, _) => Op::Recv,
            (_, 0..=9) => Op::TrySend(serial),
            _ => Op::Send(serial),
        }
    }
}

check!(mailbox, Slots, lib => {
    use lib::internal::mailbox::{channel, Receiver, SendError, Sender, TryRecvError, TrySendError};

    pub struct Real {
        sender: Sender<Payload>,
        receiver: Mutex<Option<Receiver<Payload>>>,
        ledger: Ledger,
    }
    impl Subject<Slots> for Real {
        fn new(_: &Slots, ledger: &Ledger) -> Self {
            assert_eq!(lib::internal::mailbox::CAPACITY, CAPACITY);
            let (sender, receiver) = channel();
            Self { sender, receiver: Mutex::new(Some(receiver)), ledger: ledger.clone() }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Send(value) => {
                        return match self.sender.send(self.ledger.payload(value)).await {
                            Ok(()) => Ret::Sent,
                            Err(SendError(back)) => Ret::Rejected(back.value),
                        }
                    }
                    Op::TrySend(value) => {
                        return match self.sender.try_send(self.ledger.payload(value)) {
                            Ok(()) => Ret::Sent,
                            Err(TrySendError::Full(_)) => Ret::Full,
                            Err(TrySendError::Closed(back)) => Ret::Rejected(back.value),
                        }
                    }
                    Op::DropReceiver => {
                        let receiver = self.receiver.lock().unwrap().take();
                        drop(receiver);
                        return Ret::Done;
                    }
                    _ => {}
                }
                let mut lent = Lent::new(&self.receiver);
                let Some(receiver) = &mut lent.1 else { return Ret::Done };
                match op {
                    Op::Recv => receiver.recv().await.map_or(Ret::Closed, |v| Ret::Received(v.value)),
                    Op::Close => Ret::First(receiver.close()),
                    _ => match receiver.try_recv() {
                        Ok(value) => Ret::Received(value.value),
                        Err(TryRecvError::Empty) => Ret::Empty,
                        Err(TryRecvError::Closed) => Ret::Closed,
                    },
                }
            })
        }
    }
} as Real);

/// Messages, of which some want a reply. `ask` is `Request` and then `Reply`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Actor {
    capacity: usize,
    messages: VecDeque<u32>,
    // The request of each client whose reply it can still await.
    requests: [Option<u32>; CLIENTS],
    // Whether these got a reply or were abandoned.
    settled: BTreeMap<u32, bool>,
    closed: bool,
    mailbox: bool,
}

#[derive(Clone, Copy, Debug)]
enum ActorOp {
    Tell(u32),
    TryTell(u32),
    Request(usize, u32),
    Reply(usize),
    /// Take the oldest message, and answer it if it wants that.
    Serve,
    /// Take it and drop the right to answer.
    Ignore,
    Close,
    DropMailbox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActorRet {
    Sent,
    Full,
    Rejected(u32),
    Reply(u32),
    Abandoned,
    NoRequest,
    // The message, and whether it wanted a reply.
    Message(u32, bool),
    Closed,
    First(bool),
    Done,
}

impl Actor {
    fn settle(&mut self, message: u32, answered: bool) {
        // Nobody can ask for a reply whose receiver is gone.
        if self.requests.contains(&Some(message)) {
            self.settled.insert(message, answered);
        }
    }
}

// Odd messages come from requests.
fn wants_reply(message: u32) -> bool {
    message % 2 == 1
}

impl Spec for Actor {
    type Op = ActorOp;
    type Ret = ActorRet;
    fn step(&mut self, op: &ActorOp) -> Option<ActorRet> {
        use {ActorOp::*, ActorRet as R};
        Some(match *op {
            Tell(message) | TryTell(message) | Request(_, message) if self.closed => {
                R::Rejected(message)
            }
            Tell(message) | TryTell(message) | Request(_, message)
                if self.messages.len() < self.capacity =>
            {
                self.messages.push_back(message);
                if let Request(client, _) = *op {
                    let old = self.requests[client].replace(message);
                    old.map(|old| self.settled.remove(&old));
                }
                R::Sent
            }
            TryTell(_) => R::Full,
            Tell(_) | Request(..) => return None,
            Reply(client) => {
                let Some(message) = self.requests[client] else {
                    return Some(R::NoRequest);
                };
                let answered = self.settled.remove(&message)?;
                self.requests[client] = None;
                if answered {
                    R::Reply(message)
                } else {
                    R::Abandoned
                }
            }
            _ if !self.mailbox => R::Done,
            Serve | Ignore => match self.messages.pop_front() {
                Some(message) => {
                    self.settle(message, matches!(op, Serve));
                    R::Message(message, wants_reply(message))
                }
                None if self.closed => R::Closed,
                None => return None,
            },
            Close => R::First(!std::mem::replace(&mut self.closed, true)),
            DropMailbox => {
                (self.closed, self.mailbox) = (true, false);
                for message in std::mem::take(&mut self.messages) {
                    self.settle(message, false);
                }
                R::Done
            }
        })
    }
    // A receive holds one value. A send is woken alone, and tells the next one only when it is done.
    fn kept(&self, op: &ActorOp) -> Kept {
        match op {
            ActorOp::Tell(_) | ActorOp::Request(..) => Kept::HoldsAll,
            _ => Kept::HoldsItsShare,
        }
    }
    fn dropped(&self, _: &ActorOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &ActorOp) -> Option<Line> {
        use ActorOp::*;
        matches!(op, Tell(_) | TryTell(_) | Request(..)).then(|| Line {
            id: 0,
            units: if self.closed {
                usize::MAX
            } else {
                self.capacity - self.messages.len()
            },
            needs: 1,
            rule: Rule::OvertakenOnce,
        })
    }
    fn set_aside(&self, op: &ActorOp) -> Option<ActorRet> {
        matches!(op, ActorOp::TryTell(_)).then_some(ActorRet::Full)
    }
}

impl Generate for Actor {
    fn initial(rng: &mut Rng) -> Self {
        Self {
            capacity: 1 + rng.below(3),
            messages: VecDeque::new(),
            requests: [None; CLIENTS],
            settled: BTreeMap::new(),
            closed: false,
            mailbox: true,
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> ActorOp {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> ActorOp {
        match (client, rng.below(30)) {
            (0, 0) => ActorOp::Close,
            (0, 1) => ActorOp::DropMailbox,
            (0, 2..=8) => ActorOp::Ignore,
            (0, _) => ActorOp::Serve,
            (_, 0..=4) => ActorOp::Tell(2 * serial),
            (_, 5..=8) => ActorOp::TryTell(2 * serial),
            (_, 9..=19) => ActorOp::Request(client, 2 * serial + 1),
            _ => ActorOp::Reply(client),
        }
    }
}

check!(actor, Actor, lib => {
    use lib::channel::{actor::{bounded, Address, Mailbox}, SendError, TrySendError, oneshot};
    use {ActorOp::*, ActorRet as R};
    use std::{future::Future, pin::Pin};

    pub struct Real {
        address: Address<Payload, Payload>,
        mailbox: Mutex<Option<Mailbox<Payload, Payload>>>,
        replies: [Mutex<Option<oneshot::Receiver<Payload>>>; CLIENTS],
        ledger: Ledger,
    }
    impl Subject<Actor> for Real {
        fn new(initial: &Actor, ledger: &Ledger) -> Self {
            let (address, mailbox) = bounded(initial.capacity);
            Self {
                address,
                mailbox: Mutex::new(Some(mailbox)),
                replies: [const { Mutex::new(None) }; CLIENTS],
                ledger: ledger.clone(),
            }
        }
        fn start<'a>(&'a self, op: &'a ActorOp) -> Call<'a, ActorRet> {
            Box::pin(async move {
                let rejected = |error: SendError<Payload>| R::Rejected(error.0.value);
                match *op {
                    Tell(message) => {
                        let sent = self.address.tell(self.ledger.payload(message)).await;
                        return sent.map_or_else(rejected, |()| R::Sent);
                    }
                    TryTell(message) => {
                        return match self.address.try_tell(self.ledger.payload(message)) {
                            Ok(()) => R::Sent,
                            Err(TrySendError::Full(_)) => R::Full,
                            Err(TrySendError::Closed(back)) => R::Rejected(back.value),
                        }
                    }
                    Request(client, message) => {
                        return match self.address.request(self.ledger.payload(message)).await {
                            Ok(reply) => {
                                let old = self.replies[client].lock().unwrap().replace(reply);
                                drop(old);
                                R::Sent
                            }
                            Err(error) => rejected(error),
                        }
                    }
                    Reply(client) => {
                        let mut lent = Lent::new(&self.replies[client]);
                        let Some(reply) = &mut lent.1 else { return R::NoRequest };
                        let result = std::future::poll_fn(|cx| Pin::new(&mut *reply).poll(cx)).await;
                        lent.1 = None;
                        return result.map_or(R::Abandoned, |reply| R::Reply(reply.value));
                    }
                    DropMailbox => {
                        let mailbox = self.mailbox.lock().unwrap().take();
                        drop(mailbox);
                        return R::Done;
                    }
                    Serve | Ignore | Close => {}
                }
                let mut lent = Lent::new(&self.mailbox);
                let Some(mailbox) = &mut lent.1 else { return R::Done };
                if matches!(op, Close) {
                    return R::First(mailbox.close());
                }
                let Ok(envelope) = mailbox.recv().await else { return R::Closed };
                let message = envelope.message.value;
                let wanted = envelope.reply.is_some();
                if let (Some(reply), Serve) = (envelope.reply, op) {
                    // The caller may be gone.
                    drop(reply.send(self.ledger.payload(message)));
                }
                R::Message(message, wanted)
            })
        }
    }
} as Real);
