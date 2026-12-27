//! Channels compared with sequential models, one poll at a time.

use ritsu::channel::oneshot;
use ritsu::channel::{self, actor, broadcast, mpsc, priority, rendezvous, spsc, watch};
use ritsu::channel::{TryRecvError, TrySendError};
use ritsu_stress::{explore, model, note, Ledger, Probes, Rng, Slot, Token, World};
use std::{collections::BTreeSet, future::Future, sync::Arc};

#[derive(Debug)]
enum NoSend {
    Full(Token),
    Closed(Token),
}
#[derive(Debug, PartialEq)]
enum NoRecv {
    Empty,
    Closed,
}
fn no_send(error: TrySendError<Token>) -> NoSend {
    match error {
        TrySendError::Full(v) => NoSend::Full(v),
        TrySendError::Closed(v) => NoSend::Closed(v),
    }
}
fn no_recv(error: TryRecvError) -> NoRecv {
    match error {
        TryRecvError::Empty => NoRecv::Empty,
        TryRecvError::Closed => NoRecv::Closed,
    }
}

/// One kind of queue. Values have a rank, which only `priority` uses.
trait Queue {
    type Tx: 'static;
    type Rx: 'static;
    /// Whether rank orders values before age does.
    const RANKED: bool = false;
    fn make(capacity: usize) -> (Self::Tx, Self::Rx);
    /// The real capacity for a requested one. None means unlimited.
    fn capacity(capacity: usize) -> Option<usize> {
        Some(capacity)
    }
    fn clone_tx(_: &Self::Tx) -> Option<Self::Tx> {
        None
    }
    fn clone_rx(_: &Self::Rx) -> Option<Self::Rx> {
        None
    }
    fn try_send(tx: &mut Self::Tx, rank: u8, value: Token) -> Result<(), NoSend>;
    fn try_recv(rx: &mut Self::Rx) -> Result<(u8, Token), NoRecv>;
    fn send(
        tx: &mut Self::Tx,
        rank: u8,
        value: Token,
    ) -> impl Future<Output = Result<(), Token>> + '_;
    fn recv(rx: &mut Self::Rx) -> impl Future<Output = Option<(u8, Token)>> + '_;
    /// None if this endpoint cannot close the channel.
    fn close_tx(_: &Self::Tx) -> Option<bool> {
        None
    }
    fn close_rx(rx: &Self::Rx) -> bool;
    fn len(_: &Self::Rx) -> Option<usize> {
        None
    }
}

macro_rules! plain_operations {
    () => {
        fn try_send(tx: &mut Self::Tx, _: u8, value: Token) -> Result<(), NoSend> {
            tx.try_send(value).map_err(no_send)
        }
        fn try_recv(rx: &mut Self::Rx) -> Result<(u8, Token), NoRecv> {
            rx.try_recv().map(|v| (0, v)).map_err(no_recv)
        }
        async fn send(tx: &mut Self::Tx, _: u8, value: Token) -> Result<(), Token> {
            tx.send(value).await.map_err(|e| e.0)
        }
        async fn recv(rx: &mut Self::Rx) -> Option<(u8, Token)> {
            rx.recv().await.ok().map(|v| (0, v))
        }
        fn close_tx(tx: &Self::Tx) -> Option<bool> {
            Some(tx.close())
        }
        fn close_rx(rx: &Self::Rx) -> bool {
            rx.close()
        }
    };
}

struct Mpmc;
impl Queue for Mpmc {
    type Tx = channel::Sender<Token>;
    type Rx = channel::Receiver<Token>;
    fn make(capacity: usize) -> (Self::Tx, Self::Rx) {
        channel::bounded(capacity)
    }
    fn clone_tx(tx: &Self::Tx) -> Option<Self::Tx> {
        Some(tx.clone())
    }
    fn clone_rx(rx: &Self::Rx) -> Option<Self::Rx> {
        Some(rx.clone())
    }
    fn len(rx: &Self::Rx) -> Option<usize> {
        let len = rx.len();
        assert_eq!(rx.is_empty(), len == 0);
        Some(len)
    }
    plain_operations!();
}

struct Unbounded;
impl Queue for Unbounded {
    type Tx = channel::Sender<Token>;
    type Rx = channel::Receiver<Token>;
    fn make(_: usize) -> (Self::Tx, Self::Rx) {
        channel::unbounded()
    }
    fn capacity(_: usize) -> Option<usize> {
        None
    }
    fn clone_tx(tx: &Self::Tx) -> Option<Self::Tx> {
        Some(tx.clone())
    }
    fn clone_rx(rx: &Self::Rx) -> Option<Self::Rx> {
        Some(rx.clone())
    }
    fn len(rx: &Self::Rx) -> Option<usize> {
        Some(rx.len())
    }
    plain_operations!();
}

struct Mpsc;
impl Queue for Mpsc {
    type Tx = mpsc::Sender<Token>;
    type Rx = mpsc::Receiver<Token>;
    fn make(capacity: usize) -> (Self::Tx, Self::Rx) {
        mpsc::bounded(capacity)
    }
    fn clone_tx(tx: &Self::Tx) -> Option<Self::Tx> {
        Some(tx.clone())
    }
    plain_operations!();
}

struct Spsc;
impl Queue for Spsc {
    type Tx = spsc::Sender<Token>;
    type Rx = spsc::Receiver<Token>;
    fn make(capacity: usize) -> (Self::Tx, Self::Rx) {
        spsc::bounded(capacity)
    }
    plain_operations!();
}

struct Priority;
impl Queue for Priority {
    type Tx = priority::Sender<Token>;
    type Rx = priority::Receiver<Token>;
    const RANKED: bool = true;
    fn make(capacity: usize) -> (Self::Tx, Self::Rx) {
        priority::bounded(capacity)
    }
    fn clone_tx(tx: &Self::Tx) -> Option<Self::Tx> {
        Some(tx.clone())
    }
    fn clone_rx(rx: &Self::Rx) -> Option<Self::Rx> {
        Some(rx.clone())
    }
    fn try_send(tx: &mut Self::Tx, rank: u8, value: Token) -> Result<(), NoSend> {
        tx.try_send(rank, value).map_err(no_send)
    }
    fn try_recv(rx: &mut Self::Rx) -> Result<(u8, Token), NoRecv> {
        rx.try_recv().map_err(no_recv)
    }
    async fn send(tx: &mut Self::Tx, rank: u8, value: Token) -> Result<(), Token> {
        tx.send(rank, value).await.map_err(|e| e.0)
    }
    async fn recv(rx: &mut Self::Rx) -> Option<(u8, Token)> {
        rx.recv().await.ok()
    }
    fn close_tx(tx: &Self::Tx) -> Option<bool> {
        Some(tx.close())
    }
    fn close_rx(rx: &Self::Rx) -> bool {
        rx.close()
    }
    fn len(rx: &Self::Rx) -> Option<usize> {
        Some(rx.len())
    }
}

#[cfg(target_has_atomic = "64")]
struct Mailbox;
#[cfg(target_has_atomic = "64")]
impl Queue for Mailbox {
    type Tx = ritsu::internal::mailbox::Sender<Token>;
    type Rx = ritsu::internal::mailbox::Receiver<Token>;
    fn make(_: usize) -> (Self::Tx, Self::Rx) {
        ritsu::internal::mailbox::channel()
    }
    fn capacity(_: usize) -> Option<usize> {
        Some(7)
    }
    fn clone_tx(tx: &Self::Tx) -> Option<Self::Tx> {
        Some(tx.clone())
    }
    fn try_send(tx: &mut Self::Tx, _: u8, value: Token) -> Result<(), NoSend> {
        tx.try_send(value).map_err(no_send)
    }
    fn try_recv(rx: &mut Self::Rx) -> Result<(u8, Token), NoRecv> {
        rx.try_recv().map(|v| (0, v)).map_err(no_recv)
    }
    async fn send(tx: &mut Self::Tx, _: u8, value: Token) -> Result<(), Token> {
        tx.send(value).await.map_err(|e| e.0)
    }
    async fn recv(rx: &mut Self::Rx) -> Option<(u8, Token)> {
        rx.recv().await.ok().map(|v| (0, v))
    }
    fn close_rx(rx: &Self::Rx) -> bool {
        rx.close()
    }
}

struct Actor;
impl Queue for Actor {
    type Tx = actor::Address<Token, ()>;
    type Rx = actor::Mailbox<Token, ()>;
    fn make(capacity: usize) -> (Self::Tx, Self::Rx) {
        actor::bounded(capacity)
    }
    fn clone_tx(tx: &Self::Tx) -> Option<Self::Tx> {
        Some(tx.clone())
    }
    fn try_send(tx: &mut Self::Tx, _: u8, value: Token) -> Result<(), NoSend> {
        tx.try_tell(value).map_err(no_send)
    }
    fn try_recv(rx: &mut Self::Rx) -> Result<(u8, Token), NoRecv> {
        rx.try_recv().map(|e| (0, e.message)).map_err(no_recv)
    }
    async fn send(tx: &mut Self::Tx, _: u8, value: Token) -> Result<(), Token> {
        tx.tell(value).await.map_err(|e| e.0)
    }
    async fn recv(rx: &mut Self::Rx) -> Option<(u8, Token)> {
        rx.recv().await.ok().map(|e| (0, e.message))
    }
    fn close_rx(rx: &Self::Rx) -> bool {
        rx.close()
    }
}

#[derive(Clone, Debug)]
enum Op {
    Send(u8, usize),
    Recv,
}
#[derive(Debug)]
enum Done {
    Sent(Result<(), Token>),
    Got(Option<(u8, Token)>),
}

struct QueueWorld<Q: Queue> {
    ledger: Ledger,
    txs: Vec<Slot<Q::Tx>>,
    rxs: Vec<Slot<Q::Rx>>,
    capacity: Option<usize>,
    /// Accepted values, in the order in which they must be received.
    queue: Vec<(u8, usize)>,
    closed: bool,
    sends: usize,
    recvs: usize,
}

impl<Q: Queue> QueueWorld<Q> {
    fn new(rng: &mut Rng) -> Self {
        let capacity = rng.range(1, 4);
        let (tx, rx) = Q::make(capacity);
        Self {
            ledger: Ledger::new(),
            txs: vec![Slot::new(tx)],
            rxs: vec![Slot::new(rx)],
            capacity: Q::capacity(capacity),
            queue: Vec::new(),
            closed: false,
            sends: 0,
            recvs: 0,
        }
    }
    fn full(&self) -> bool {
        self.capacity.is_some_and(|limit| self.queue.len() >= limit)
    }
    fn accept(&mut self, rank: u8, id: usize) {
        assert!(!self.closed, "accepted a value after closing");
        assert!(!self.full(), "accepted a value beyond the capacity");
        let end = self.queue.len();
        let place = self
            .queue
            .iter()
            .position(|&(other, _)| Q::RANKED && other < rank);
        self.queue.insert(place.unwrap_or(end), (rank, id));
    }
    fn receive(&mut self, rank: u8, value: &Token) {
        assert!(
            !self.queue.is_empty(),
            "received {value:?} from an empty queue"
        );
        let (expected_rank, id) = self.queue.remove(0);
        assert_eq!(value.id, id, "values out of order");
        if Q::RANKED {
            assert_eq!(rank, expected_rank);
        }
    }
    fn close(&mut self, first: bool) {
        assert_eq!(first, !self.closed, "close reported the wrong caller");
        self.closed = true;
    }
}

impl<Q: Queue> World<'static> for QueueWorld<Q> {
    type Tag = Op;
    type Out = Done;

    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, Op, Done>) {
        let tx = (!self.txs.is_empty()).then(|| self.txs[rng.below(self.txs.len())].clone());
        let rx = (!self.rxs.is_empty()).then(|| self.rxs[rng.below(self.rxs.len())].clone());
        let rank = rng.below(3) as u8;
        match rng.below(100) {
            0..=29 => {
                let Some(mut tx) = tx.and_then(|tx| tx.lend()) else {
                    return;
                };
                let value = self.ledger.token();
                self.sends += 1;
                probes.start(Op::Send(rank, value.id), async move {
                    Done::Sent(Q::send(&mut tx, rank, value).await)
                });
            }
            30..=59 => {
                let Some(mut rx) = rx.and_then(|rx| rx.lend()) else {
                    return;
                };
                self.recvs += 1;
                probes.start(Op::Recv, async move { Done::Got(Q::recv(&mut rx).await) });
            }
            60..=69 => {
                let Some(tx) = tx else { return };
                let value = self.ledger.token();
                let id = value.id;
                let Some(result) = tx.with(|tx| Q::try_send(tx, rank, value)) else {
                    return;
                };
                note(|| format!("try_send rank {rank} #{id}: {result:?}"));
                match result {
                    Ok(()) => self.accept(rank, id),
                    Err(NoSend::Full(v)) => {
                        assert_eq!(v.id, id);
                        assert!(!self.closed, "Full after closing");
                        // Free capacity can be set aside for an overtaken send.
                        assert!(self.full() || self.sends > 0, "Full with free capacity");
                    }
                    Err(NoSend::Closed(v)) => {
                        assert_eq!(v.id, id);
                        assert!(self.closed, "Closed while open");
                    }
                }
            }
            70..=79 => {
                let Some(result) = rx.and_then(|rx| rx.with(Q::try_recv)) else {
                    return;
                };
                note(|| format!("try_recv: {result:?}"));
                match result {
                    Ok((rank, value)) => self.receive(rank, &value),
                    Err(NoRecv::Empty) => {
                        assert!(
                            !self.closed || !self.queue.is_empty(),
                            "Empty after closing"
                        );
                        assert!(self.queue.is_empty() || self.recvs > 0, "Empty with values");
                    }
                    Err(NoRecv::Closed) => {
                        assert!(self.closed && self.queue.is_empty(), "Closed too early")
                    }
                }
            }
            80..=86 => {
                let more = tx.and_then(|tx| tx.with(|tx| Q::clone_tx(tx))).flatten();
                if let Some(more) = more.filter(|_| self.txs.len() < 6) {
                    note(|| "clone sender".into());
                    self.txs.push(Slot::new(more));
                }
            }
            87..=93 => {
                let more = rx.and_then(|rx| rx.with(|rx| Q::clone_rx(rx))).flatten();
                if let Some(more) = more.filter(|_| self.rxs.len() < 6) {
                    note(|| "clone receiver".into());
                    self.rxs.push(Slot::new(more));
                }
            }
            94..=95 => {
                let index = rng.below(self.txs.len().max(1));
                let Some(tx) = self.txs.get(index).and_then(Slot::take) else {
                    return;
                };
                note(|| "drop sender".into());
                self.txs.remove(index);
                drop(tx);
                self.closed |= self.txs.is_empty();
            }
            96..=97 => {
                let index = rng.below(self.rxs.len().max(1));
                let Some(rx) = self.rxs.get(index).and_then(Slot::take) else {
                    return;
                };
                note(|| "drop receiver".into());
                self.rxs.remove(index);
                drop(rx);
                if self.rxs.is_empty() {
                    self.closed = true;
                    for (_, id) in self.queue.drain(..) {
                        assert!(self.ledger.dropped(id), "#{id} outlives the receivers");
                    }
                }
            }
            98 => {
                let first = tx.and_then(|tx| tx.with(|tx| Q::close_tx(tx))).flatten();
                if let Some(first) = first {
                    note(|| "close by sender".into());
                    self.close(first);
                }
            }
            _ => {
                if let Some(first) = rx.and_then(|rx| rx.with(|rx| Q::close_rx(rx))) {
                    note(|| "close by receiver".into());
                    self.close(first);
                }
            }
        }
    }

    fn ready(&mut self, op: Op, done: Done) {
        match (op, done) {
            (Op::Send(rank, id), Done::Sent(result)) => {
                self.sends -= 1;
                match result {
                    Ok(()) => self.accept(rank, id),
                    Err(value) => {
                        assert_eq!(value.id, id);
                        assert!(self.closed, "send failed while open");
                    }
                }
            }
            (Op::Recv, Done::Got(result)) => {
                self.recvs -= 1;
                match result {
                    Some((rank, value)) => self.receive(rank, &value),
                    None => assert!(
                        self.closed && self.queue.is_empty(),
                        "recv failed too early"
                    ),
                }
            }
            pair => panic!("mismatched {pair:?}"),
        }
    }

    fn cancelled(&mut self, op: Op, _: bool, _: bool) {
        match op {
            Op::Send(_, id) => {
                self.sends -= 1;
                assert!(self.ledger.dropped(id), "a cancelled send kept #{id}");
            }
            Op::Recv => self.recvs -= 1,
        }
    }

    fn check(&mut self, _: &Probes<'static, Op, Done>) {
        for rx in &self.rxs {
            if let Some(len) = rx.with(|rx| Q::len(rx)).flatten() {
                assert_eq!(len, self.queue.len(), "len");
            }
        }
        for &(_, id) in &self.queue {
            assert!(!self.ledger.dropped(id), "accepted #{id} was dropped");
        }
    }

    fn idle(&mut self, probes: &Probes<'static, Op, Done>) {
        for (op, _) in probes.iter() {
            assert!(!self.closed, "{op:?} sleeps on a closed channel");
            match op {
                Op::Send(..) => assert!(self.full(), "{op:?} sleeps with free capacity"),
                Op::Recv => assert!(self.queue.is_empty(), "{op:?} sleeps with values"),
            }
        }
    }
}

fn queue<Q: Queue>(name: &str) {
    model(name, 120, |rng, steps| {
        let mut world = QueueWorld::<Q>::new(rng);
        explore(&mut world, rng, steps);
        let ledger = world.ledger.clone();
        drop(world);
        ledger.verify();
    });
}

#[test]
fn mpmc_model() {
    queue::<Mpmc>("mpmc_model");
}
#[test]
fn unbounded_model() {
    queue::<Unbounded>("unbounded_model");
}
#[test]
fn mpsc_model() {
    queue::<Mpsc>("mpsc_model");
}
#[test]
fn spsc_model() {
    queue::<Spsc>("spsc_model");
}
#[test]
fn priority_model() {
    queue::<Priority>("priority_model");
}
#[cfg(target_has_atomic = "64")]
#[test]
fn mailbox_model() {
    queue::<Mailbox>("mailbox_model");
}
#[test]
fn actor_model() {
    queue::<Actor>("actor_model");
}

/// A channel without a buffer. A value belongs to its sender until a receive
/// returns it, so a send succeeds only afterwards.
struct Meeting {
    ledger: Ledger,
    txs: Vec<Slot<rendezvous::Sender<Token>>>,
    rxs: Vec<Slot<rendezvous::Receiver<Token>>>,
    sent: BTreeSet<usize>,
    received: BTreeSet<usize>,
    /// Sends dropped after their value was taken.
    unsure: BTreeSet<usize>,
    /// Offered values that nobody took yet.
    offered: BTreeSet<usize>,
    closed: bool,
    recvs: usize,
}
impl Meeting {
    fn take(&mut self, id: usize) {
        assert!(!self.closed, "#{id} was taken after closing");
        assert!(self.offered.remove(&id), "#{id} was not on offer");
        assert!(self.received.insert(id));
    }
}

impl World<'static> for Meeting {
    type Tag = Op;
    type Out = Done;

    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, Op, Done>) {
        let tx = (!self.txs.is_empty()).then(|| self.txs[rng.below(self.txs.len())].clone());
        let rx = (!self.rxs.is_empty()).then(|| self.rxs[rng.below(self.rxs.len())].clone());
        match rng.below(100) {
            0..=29 => {
                let Some(tx) = tx.and_then(|tx| tx.lend()) else {
                    return;
                };
                let value = self.ledger.token();
                probes.start(Op::Send(0, value.id), async move {
                    Done::Sent(tx.send(value).await.map_err(|e| e.0))
                });
            }
            30..=59 => {
                let Some(rx) = rx.and_then(|rx| rx.lend()) else {
                    return;
                };
                self.recvs += 1;
                probes.start(Op::Recv, async move {
                    Done::Got(rx.recv().await.ok().map(|v| (0, v)))
                });
            }
            60..=79 => {
                let Some(result) = rx.and_then(|rx| rx.with(|rx| rx.try_recv())) else {
                    return;
                };
                note(|| format!("try_recv: {result:?}"));
                match result {
                    Ok(value) => self.take(value.id),
                    Err(TryRecvError::Empty) => {
                        assert!(!self.closed);
                        // An offer can be set aside for an overtaken receive.
                        assert!(self.offered.is_empty() || self.recvs > 0);
                    }
                    Err(TryRecvError::Closed) => assert!(self.closed),
                }
            }
            80..=86 => {
                let more = tx.and_then(|tx| tx.with(|tx| tx.clone()));
                if let Some(more) = more.filter(|_| self.txs.len() < 5) {
                    self.txs.push(Slot::new(more));
                }
            }
            87..=93 => {
                let more = rx.and_then(|rx| rx.with(|rx| rx.clone()));
                if let Some(more) = more.filter(|_| self.rxs.len() < 5) {
                    self.rxs.push(Slot::new(more));
                }
            }
            94..=95 => {
                let index = rng.below(self.txs.len().max(1));
                if self.txs.get(index).and_then(Slot::take).is_some() {
                    note(|| "drop sender".into());
                    self.txs.remove(index);
                    self.closed |= self.txs.is_empty();
                }
            }
            96..=97 => {
                let index = rng.below(self.rxs.len().max(1));
                if self.rxs.get(index).and_then(Slot::take).is_some() {
                    note(|| "drop receiver".into());
                    self.rxs.remove(index);
                    self.closed |= self.rxs.is_empty();
                }
            }
            _ => {
                if let Some(first) = tx.and_then(|tx| tx.with(|tx| tx.close())) {
                    note(|| "close".into());
                    assert_eq!(first, !self.closed);
                    self.closed = true;
                }
            }
        }
    }
    fn ready(&mut self, op: Op, done: Done) {
        match (op, done) {
            (Op::Send(_, id), Done::Sent(Ok(()))) => {
                assert!(self.received.contains(&id), "#{id} was sent to nobody");
                assert!(self.sent.insert(id));
            }
            (Op::Send(_, id), Done::Sent(Err(value))) => {
                assert_eq!(value.id, id);
                assert!(self.closed, "send failed while open");
                assert!(!self.received.contains(&id));
                self.offered.remove(&id);
            }
            (Op::Recv, Done::Got(result)) => {
                self.recvs -= 1;
                match result {
                    Some((_, value)) => self.take(value.id),
                    None => assert!(self.closed, "recv failed while open"),
                }
            }
            pair => panic!("mismatched {pair:?}"),
        }
    }
    fn pending(&mut self, op: &Op) {
        if let Op::Send(_, id) = op {
            assert!(
                !self.received.contains(id),
                "#{id} waits after it was taken"
            );
            self.offered.insert(*id);
        }
    }
    fn cancelled(&mut self, op: Op, _: bool, _: bool) {
        match op {
            Op::Recv => self.recvs -= 1,
            Op::Send(_, id) if self.received.contains(&id) => {
                self.unsure.insert(id);
            }
            Op::Send(_, id) => {
                self.offered.remove(&id);
                assert!(self.ledger.dropped(id), "a cancelled send kept #{id}");
            }
        }
    }
    fn check(&mut self, _: &Probes<'static, Op, Done>) {
        for &id in &self.offered {
            assert!(!self.ledger.dropped(id), "offered #{id} was dropped");
        }
    }
    fn idle(&mut self, probes: &Probes<'static, Op, Done>) {
        let sends = probes
            .iter()
            .filter(|(op, _)| matches!(op, Op::Send(..)))
            .count();
        assert!(
            sends == 0 || self.recvs == 0,
            "a sender and a receiver both sleep"
        );
        assert!(
            probes.is_empty() || !self.closed,
            "an operation sleeps on a closed channel"
        );
        for id in self.received.difference(&self.sent) {
            assert!(self.unsure.contains(id), "#{id} arrived but was not sent");
        }
    }
}

fn meeting(rng: &mut Rng, steps: usize) {
    let (tx, rx) = rendezvous::channel();
    let mut world = Meeting {
        ledger: Ledger::new(),
        txs: vec![Slot::new(tx)],
        rxs: vec![Slot::new(rx)],
        sent: BTreeSet::new(),
        received: BTreeSet::new(),
        unsure: BTreeSet::new(),
        offered: BTreeSet::new(),
        closed: false,
        recvs: 0,
    };
    explore(&mut world, rng, steps);
    let ledger = world.ledger.clone();
    drop(world);
    ledger.verify();
}

#[test]
fn rendezvous_model() {
    model("rendezvous_model", 120, meeting);
}

/// Broadcast and watch keep one revision number per receiver.
struct Fanout<T, R> {
    ledger: Ledger,
    txs: Vec<T>,
    rxs: Vec<(Slot<R>, Slot<usize>)>,
    values: Vec<usize>,
    capacity: usize,
    closed: bool,
}

type CastDone = (Slot<usize>, Result<Arc<Token>, broadcast::RecvError>);

impl<T, R> Fanout<T, R> {
    /// The expected outcome for a receiver, which also advances its position.
    fn next(&self, seen: &mut usize) -> Option<Result<usize, broadcast::RecvError>> {
        let oldest = self.values.len().saturating_sub(self.capacity);
        if *seen < oldest {
            let missed = oldest - *seen;
            *seen = oldest;
            return Some(Err(broadcast::RecvError::Lagged(missed as u64)));
        }
        if *seen < self.values.len() {
            *seen += 1;
            return Some(Ok(self.values[*seen - 1]));
        }
        self.closed.then_some(Err(broadcast::RecvError::Closed))
    }
}

struct Cast(Fanout<broadcast::Sender<Token>, broadcast::Receiver<Token>>);
impl World<'static> for Cast {
    type Tag = usize;
    type Out = CastDone;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, usize, CastDone>) {
        let world = &mut self.0;
        let receivers = world.rxs.len();
        let rx = (receivers > 0).then(|| world.rxs[rng.below(receivers)].clone());
        match rng.below(100) {
            0..=39 => {
                let Some((mut rx, seen)) = rx.and_then(|(rx, seen)| Some((rx.lend()?, seen)))
                else {
                    return;
                };
                probes.start(0, async move { (seen, rx.recv().await) });
            }
            40..=69 => {
                let Some(tx) = world.txs.first() else { return };
                let value = world.ledger.token();
                let id = value.id;
                let result = tx.send(value).map_err(|e| e.0.id);
                note(|| format!("send #{id}: {result:?}"));
                if world.closed || receivers == 0 {
                    assert_eq!(result, Err(id));
                } else {
                    assert_eq!(result, Ok(receivers));
                    world.values.push(id);
                }
            }
            70..=79 => {
                let Some((rx, seen)) = rx else { return };
                let Some(result) = rx.with(|rx| rx.try_recv()) else {
                    return;
                };
                note(|| format!("try_recv: {result:?}"));
                let expected = seen.with(|seen| world.next(seen)).unwrap();
                let result = match result {
                    Ok(value) => Some(Ok(value.id)),
                    Err(broadcast::TryRecvError::Empty) => None,
                    Err(broadcast::TryRecvError::Lagged(n)) => {
                        Some(Err(broadcast::RecvError::Lagged(n)))
                    }
                    Err(broadcast::TryRecvError::Closed) => Some(Err(broadcast::RecvError::Closed)),
                };
                assert_eq!(result, expected);
            }
            80..=84 => {
                let Some((rx, seen)) = rx.filter(|_| receivers < 6) else {
                    return;
                };
                let Some(copy) = rx.with(|rx| rx.clone()) else {
                    return;
                };
                note(|| "clone receiver".into());
                let seen = seen.with(|seen| *seen).unwrap();
                world.rxs.push((Slot::new(copy), Slot::new(seen)));
            }
            85..=89 => {
                let Some(tx) = world.txs.first().filter(|_| receivers < 6) else {
                    return;
                };
                note(|| "subscribe".into());
                let seen = Slot::new(world.values.len());
                world.rxs.push((Slot::new(tx.subscribe()), seen));
            }
            90..=94 => {
                if receivers == 0 {
                    return;
                }
                let index = rng.below(receivers);
                if world.rxs[index].0.take().is_some() {
                    note(|| "drop receiver".into());
                    world.rxs.remove(index);
                }
            }
            95..=96 => {
                if let Some(tx) = world.txs.first().cloned() {
                    world.txs.push(tx);
                }
            }
            97..=98 => {
                if world.txs.pop().is_some() {
                    note(|| "drop sender".into());
                    world.closed |= world.txs.is_empty();
                }
            }
            _ => {
                if let Some(tx) = world.txs.first() {
                    note(|| "close".into());
                    assert_eq!(tx.close(), !world.closed);
                    world.closed = true;
                }
            }
        }
        if let Some(tx) = self.0.txs.first() {
            assert_eq!(tx.receiver_count(), self.0.rxs.len());
        }
    }
    fn ready(&mut self, _: usize, (seen, result): CastDone) {
        let expected = seen.with(|seen| self.0.next(seen)).unwrap();
        assert_eq!(Some(result.map(|v| v.id)), expected);
    }
}

#[test]
fn broadcast_model() {
    model("broadcast_model", 120, |rng, steps| {
        let capacity = rng.range(1, 5);
        let (tx, rx) = broadcast::channel(capacity);
        let mut world = Cast(Fanout {
            ledger: Ledger::new(),
            txs: vec![tx],
            rxs: vec![(Slot::new(rx), Slot::new(0))],
            values: Vec::new(),
            capacity,
            closed: false,
        });
        explore(&mut world, rng, steps);
        let ledger = world.0.ledger.clone();
        drop(world);
        ledger.verify();
    });
}

type WatchDone = (Slot<usize>, Result<Arc<Token>, watch::RecvError>);
struct Watch {
    world: Fanout<watch::Sender<Token>, watch::Receiver<Token>>,
}
impl World<'static> for Watch {
    type Tag = usize;
    type Out = WatchDone;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, usize, WatchDone>) {
        let world = &mut self.world;
        let receivers = world.rxs.len();
        let rx = (receivers > 0).then(|| world.rxs[rng.below(receivers)].clone());
        match rng.below(100) {
            0..=39 => {
                let Some((mut rx, seen)) = rx.and_then(|(rx, seen)| Some((rx.lend()?, seen)))
                else {
                    return;
                };
                probes.start(0, async move { (seen, rx.changed().await) });
            }
            40..=69 => {
                let Some(tx) = world.txs.first() else { return };
                let value = world.ledger.token();
                let id = value.id;
                if rng.chance(50) {
                    // Rejected without receivers, which keeps the old value.
                    let result = tx.send(value).map_err(|e| e.0.id);
                    note(|| format!("send #{id}: {result:?}"));
                    if world.closed || receivers == 0 {
                        assert_eq!(result, Err(id));
                    } else {
                        assert_eq!(result, Ok(receivers));
                        world.values.push(id);
                    }
                } else {
                    // Stored in any case, for later subscribers.
                    let result = tx.send_replace(value);
                    note(|| format!("send_replace #{id}: {result:?}"));
                    match result {
                        Ok(old) => {
                            assert!(!world.closed);
                            assert_eq!(Some(&old.id), world.values.last());
                            world.values.push(id);
                        }
                        Err(error) => assert!(world.closed && error.0.id == id),
                    }
                }
                assert_eq!(Some(&tx.latest().id), world.values.last());
            }
            70..=79 => {
                let latest = rx.and_then(|(rx, _)| rx.with(|rx| rx.latest()));
                if let Some(latest) = latest {
                    assert_eq!(Some(&latest.id), world.values.last(), "stale latest");
                }
            }
            80..=89 => {
                let Some(tx) = world.txs.first().filter(|_| receivers < 6) else {
                    return;
                };
                note(|| "subscribe".into());
                let seen = Slot::new(world.values.len());
                world.rxs.push((Slot::new(tx.subscribe()), seen));
            }
            90..=96 => {
                if receivers == 0 {
                    return;
                }
                let index = rng.below(receivers);
                if world.rxs[index].0.take().is_some() {
                    note(|| "drop receiver".into());
                    world.rxs.remove(index);
                }
            }
            97..=98 => {
                if world.txs.pop().is_some() {
                    note(|| "drop sender".into());
                    world.closed = true;
                }
            }
            _ => {
                if let Some(tx) = world.txs.first() {
                    note(|| "close".into());
                    assert_eq!(tx.close(), !world.closed);
                    world.closed = true;
                }
            }
        }
    }
    fn ready(&mut self, _: usize, (seen, value): WatchDone) {
        let newest = self.world.values.len();
        let seen = seen.with(|seen| std::mem::replace(seen, newest)).unwrap();
        match value {
            Ok(value) => {
                assert!(seen < newest, "reported an old value as new");
                assert_eq!(Some(&value.id), self.world.values.last());
            }
            Err(_) => assert!(self.world.closed && seen == newest, "ended too early"),
        }
    }
    fn idle(&mut self, probes: &Probes<'static, usize, WatchDone>) {
        assert!(probes.is_empty() || !self.world.closed);
    }
}

fn watching(rng: &mut Rng, steps: usize) {
    let ledger = Ledger::new();
    let first = ledger.token();
    let values = vec![first.id];
    let (tx, rx) = watch::channel(first);
    let mut world = Watch {
        world: Fanout {
            ledger: ledger.clone(),
            txs: vec![tx],
            rxs: vec![(Slot::new(rx), Slot::new(1))],
            values,
            capacity: 1,
            closed: false,
        },
    };
    explore(&mut world, rng, steps);
    drop(world);
    ledger.verify();
}

#[test]
fn watch_model() {
    model("watch_model", 120, watching);
}

#[derive(Default)]
struct Single {
    ledger: Ledger,
    tx: Option<oneshot::Sender<Token>>,
    sent: Option<usize>,
    started: bool,
}
impl World<'static> for Single {
    type Tag = usize;
    type Out = Option<Token>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, usize, Option<Token>>) {
        if probes.is_empty() {
            // Every round uses a new channel.
            let (tx, rx) = oneshot::channel();
            (self.tx, self.sent, self.started) = (Some(tx), None, true);
            probes.start(0, async move { rx.await.ok() });
        } else if rng.chance(30) {
            let Some(tx) = self.tx.take() else { return };
            if rng.chance(30) {
                note(|| "drop sender".into());
                return;
            }
            let value = self.ledger.token();
            note(|| "send".into());
            self.sent = Some(value.id);
            tx.send(value).expect("the receiver exists");
        }
    }
    fn ready(&mut self, _: usize, value: Option<Token>) {
        assert!(self.tx.is_none(), "resolved while the sender exists");
        assert_eq!(value.map(|v| v.id), self.sent);
    }
    fn pending(&mut self, _: &usize) {
        assert!(self.tx.is_some(), "pending after the sender ended");
    }
    fn cancelled(&mut self, _: usize, _: bool, _: bool) {
        if let Some(id) = self.sent {
            assert!(
                self.ledger.dropped(id),
                "an unread value outlives the receiver"
            );
        }
        if let Some(tx) = self.tx.take() {
            let value = self.ledger.token();
            assert!(tx.send(value).is_err(), "sent without a receiver");
        }
    }
}

#[test]
fn oneshot_model() {
    model("oneshot_model", 120, |rng, steps| {
        let mut world = Single::default();
        explore(&mut world, rng, steps);
        let ledger = world.ledger.clone();
        drop(world);
        ledger.verify();
    });
}

/// Requests with replies. Each call must end exactly as the actor decided.
struct Service {
    ledger: Ledger,
    address: Option<actor::Address<Token, Token>>,
    mailbox: Option<actor::Mailbox<Token, Token>>,
    rights: Vec<(usize, oneshot::Sender<Token>)>,
    /// Reply expected by a request. None means abandoned.
    replies: std::collections::BTreeMap<usize, Option<usize>>,
    handled: BTreeSet<usize>,
}
impl World<'static> for Service {
    type Tag = usize;
    type Out = Result<Token, actor::AskError<Token>>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, usize, Self::Out>) {
        match rng.below(100) {
            0..=44 => {
                let Some(address) = self.address.clone() else {
                    return;
                };
                let message = self.ledger.token();
                probes.start(message.id, async move { address.ask(message).await });
            }
            45..=69 => {
                let Some(mailbox) = &mut self.mailbox else {
                    return;
                };
                if let Ok(envelope) = mailbox.try_recv() {
                    note(|| format!("handle {:?}", envelope.message));
                    let id = envelope.message.id;
                    assert!(self.handled.insert(id));
                    self.rights
                        .push((id, envelope.reply.expect("ask has a reply right")));
                }
            }
            70..=97 => {
                if self.rights.is_empty() {
                    return;
                }
                let (id, right) = self.rights.swap_remove(rng.below(self.rights.len()));
                if rng.chance(20) {
                    note(|| format!("abandon {id}"));
                    self.replies.insert(id, None);
                } else {
                    let reply = self.ledger.token();
                    note(|| format!("reply to {id} with {reply:?}"));
                    self.replies.insert(id, Some(reply.id));
                    drop(right.send(reply));
                }
            }
            98 => {
                note(|| "drop mailbox".into());
                self.mailbox = None;
            }
            _ => {
                note(|| "drop address".into());
                self.address = None;
            }
        }
    }
    fn ready(&mut self, id: usize, out: Self::Out) {
        match out {
            Ok(reply) => assert_eq!(self.replies.get(&id), Some(&Some(reply.id))),
            Err(actor::AskError::Closed(message)) => {
                assert_eq!(message.id, id);
                assert!(self.mailbox.is_none() && !self.handled.contains(&id));
            }
            Err(actor::AskError::Abandoned) => {
                let dropped = self.mailbox.is_none() && !self.handled.contains(&id);
                assert!(
                    dropped || self.replies.get(&id) == Some(&None),
                    "abandoned {id}"
                );
            }
        }
    }
    fn idle(&mut self, probes: &Probes<'static, usize, Self::Out>) {
        for (id, _) in probes.iter() {
            assert!(
                !self.replies.contains_key(id),
                "call {id} sleeps after its reply"
            );
            let held = self.rights.iter().any(|(other, _)| other == id);
            assert!(
                held || self.mailbox.is_some(),
                "call {id} sleeps without an actor"
            );
        }
    }
}

#[test]
fn actor_replies() {
    model("actor_replies", 150, |rng, steps| {
        let (address, mailbox) = actor::bounded(rng.range(1, 4));
        let mut world = Service {
            ledger: Ledger::new(),
            address: Some(address),
            mailbox: Some(mailbox),
            rights: Vec::new(),
            replies: Default::default(),
            handled: BTreeSet::new(),
        };
        explore(&mut world, rng, steps);
        let ledger = world.ledger.clone();
        drop(world);
        ledger.verify();
    });
}
