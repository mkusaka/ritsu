//! `rendezvous`, `priority` and `pipe` of `ritsu::channel`.
use ritsu_check::{
    check, Call, Change, Dropped, Generate, Kept, Ledger, Line, Payload, Rng, Rule, Spec, Subject,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
};

#[derive(Clone, Copy, Debug)]
enum Op {
    Send(u32),
    Recv,
    TryRecv,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Sent,
    Rejected(u32),
    Received(u32),
    Empty,
    Closed,
    First(bool),
}

/// A value stays with its waiting send until a receive takes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Handoff {
    offers: VecDeque<u32>,
    // Their sends did not return yet.
    taken: Vec<u32>,
    closed: bool,
}

impl Spec for Handoff {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            // A value that was taken before the close was sent.
            Op::Send(value) if self.taken.contains(&value) => Ret::Sent,
            Op::Send(value) if self.closed => Ret::Rejected(value),
            Op::Send(_) => return None,
            Op::Recv | Op::TryRecv if self.closed => Ret::Closed,
            Op::Recv | Op::TryRecv => match self.offers.pop_front() {
                Some(value) => {
                    self.taken.push(value);
                    Ret::Received(value)
                }
                None if matches!(op, Op::TryRecv) => Ret::Empty,
                None => return None,
            },
            Op::Close => Ret::First(!std::mem::replace(&mut self.closed, true)),
        })
    }

    fn kept(&self, _: &Op) -> Kept {
        Kept::HoldsItsShare
    }
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }

    fn line(&self, op: &Op) -> Option<Line> {
        let (id, units) = match op {
            Op::Send(value) => (0, usize::from(self.taken.contains(value)) * usize::MAX),
            Op::Recv | Op::TryRecv => (1, self.offers.len()),
            Op::Close => return None,
        };
        Some(Line {
            id,
            units: if self.closed { usize::MAX } else { units },
            needs: 1,
            rule: Rule::OvertakenOnce,
        })
    }

    fn set_aside(&self, op: &Op) -> Option<Ret> {
        matches!(op, Op::TryRecv).then_some(Ret::Empty)
    }

    // Only a waiting send offers its value.
    fn waiting(&mut self, change: Change, op: &Op, _: usize) -> bool {
        let Op::Send(value) = op else { return true };
        if change == Change::Joined {
            self.offers.push_back(*value);
            return !self.closed;
        }
        self.offers.retain(|other| other != value);
        self.taken.retain(|other| other != value);
        true
    }
}

impl Generate for Handoff {
    fn initial(_: &mut Rng) -> Self {
        Self::default()
    }
    fn op(&self, rng: &mut Rng, serial: u32) -> Op {
        match rng.below(30) {
            0..=12 => Op::Send(serial),
            13..=22 => Op::Recv,
            23..=28 => Op::TryRecv,
            _ => Op::Close,
        }
    }
}

check!(rendezvous, Handoff, lib => {
    use lib::channel::{rendezvous::{channel, Receiver, Sender}, SendError, TryRecvError};

    pub struct Real {
        sender: Sender<Payload>,
        receiver: Receiver<Payload>,
        ledger: Ledger,
    }
    impl Subject<Handoff> for Real {
        fn new(_: &Handoff, ledger: &Ledger) -> Self {
            let (sender, receiver) = channel();
            Self { sender, receiver, ledger: ledger.clone() }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Send(value) => match self.sender.send(self.ledger.payload(value)).await {
                        Ok(()) => Ret::Sent,
                        Err(SendError(back)) => Ret::Rejected(back.value),
                    },
                    Op::Recv => match self.receiver.recv().await {
                        Ok(value) => Ret::Received(value.value),
                        Err(_) => Ret::Closed,
                    },
                    Op::TryRecv => match self.receiver.try_recv() {
                        Ok(value) => Ret::Received(value.value),
                        Err(TryRecvError::Empty) => Ret::Empty,
                        Err(TryRecvError::Closed) => Ret::Closed,
                    },
                    Op::Close => Ret::First(self.sender.close()),
                }
            })
        }
    }
} as Real);

/// Highest priority first, then the order of arrival. Waiting calls race.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Ranked {
    // By the distance from the highest priority.
    values: BTreeMap<(u8, u64), u32>,
    arrivals: u64,
    capacity: usize,
    closed: bool,
}

#[derive(Clone, Copy, Debug)]
enum RankedOp {
    Send(u8, u32),
    TrySend(u8, u32),
    Recv,
    TryRecv,
    Close,
    Len,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RankedRet {
    Sent,
    Full,
    Rejected(u32),
    Received(u8, u32),
    Empty,
    Closed,
    First(bool),
    Count(usize),
}

impl Spec for Ranked {
    type Op = RankedOp;
    type Ret = RankedRet;

    fn step(&mut self, op: &RankedOp) -> Option<RankedRet> {
        use {RankedOp::*, RankedRet as R};
        Some(match *op {
            Send(_, value) | TrySend(_, value) if self.closed => R::Rejected(value),
            Send(priority, value) | TrySend(priority, value)
                if self.values.len() < self.capacity =>
            {
                self.arrivals += 1;
                self.values
                    .insert((u8::MAX - priority, self.arrivals), value);
                R::Sent
            }
            Send(..) => return None,
            TrySend(..) => R::Full,
            Recv | TryRecv => match self.values.pop_first() {
                Some(((rank, _), value)) => R::Received(u8::MAX - rank, value),
                None if self.closed => R::Closed,
                None if matches!(op, TryRecv) => R::Empty,
                None => return None,
            },
            Close => R::First(!std::mem::replace(&mut self.closed, true)),
            Len => R::Count(self.values.len()),
        })
    }

    fn dropped(&self, _: &RankedOp) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Ranked {
    fn initial(rng: &mut Rng) -> Self {
        Self {
            values: BTreeMap::new(),
            arrivals: 0,
            capacity: 1 + rng.below(3),
            closed: false,
        }
    }
    fn op(&self, rng: &mut Rng, serial: u32) -> RankedOp {
        let priority = [0, 1, u8::MAX][rng.below(3)];
        match rng.below(40) {
            0..=12 => RankedOp::Send(priority, serial),
            13..=18 => RankedOp::TrySend(priority, serial),
            19..=31 => RankedOp::Recv,
            32..=37 => RankedOp::TryRecv,
            38 => RankedOp::Len,
            _ => RankedOp::Close,
        }
    }
}

check!(priority, Ranked, lib => {
    use lib::channel::{priority::{bounded, Receiver, Sender}, SendError, TryRecvError, TrySendError};
    use {RankedOp::*, RankedRet as R};

    pub struct Real {
        sender: Sender<Payload>,
        receiver: Receiver<Payload>,
        ledger: Ledger,
    }
    impl Subject<Ranked> for Real {
        fn new(initial: &Ranked, ledger: &Ledger) -> Self {
            let (sender, receiver) = bounded(initial.capacity);
            Self { sender, receiver, ledger: ledger.clone() }
        }
        fn start<'a>(&'a self, op: &'a RankedOp) -> Call<'a, RankedRet> {
            Box::pin(async move {
                match *op {
                    Send(priority, value) => {
                        match self.sender.send(priority, self.ledger.payload(value)).await {
                            Ok(()) => R::Sent,
                            Err(SendError(back)) => R::Rejected(back.value),
                        }
                    }
                    TrySend(priority, value) => {
                        match self.sender.try_send(priority, self.ledger.payload(value)) {
                            Ok(()) => R::Sent,
                            Err(TrySendError::Full(_)) => R::Full,
                            Err(TrySendError::Closed(back)) => R::Rejected(back.value),
                        }
                    }
                    Recv => match self.receiver.recv().await {
                        Ok((priority, value)) => R::Received(priority, value.value),
                        Err(_) => R::Closed,
                    },
                    TryRecv => match self.receiver.try_recv() {
                        Ok((priority, value)) => R::Received(priority, value.value),
                        Err(TryRecvError::Empty) => R::Empty,
                        Err(TryRecvError::Closed) => R::Closed,
                    },
                    Close => R::First(self.sender.close()),
                    Len => R::Count(self.receiver.len()),
                }
            })
        }
    }
} as Real);

/// A byte stream. Client 0 writes and client 1 reads.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Stream {
    bytes: VecDeque<u8>,
    capacity: usize,
    // No more bytes will come, or nobody reads them.
    closed: bool,
    ends: [bool; 2],
}

#[derive(Clone, Copy, Debug)]
enum StreamOp {
    /// This many bytes, counted up from the first.
    Write(u8, usize),
    Read(usize),
    CloseWrite,
    DropWriter,
    DropReader,
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum StreamRet {
    Wrote(usize),
    Bytes(Vec<u8>),
    BrokenPipe,
    Done,
    NoEnd,
}

fn text(first: u8, len: usize) -> Vec<u8> {
    (0..len as u8).map(|n| first.wrapping_add(n)).collect()
}

impl Stream {
    fn put(&mut self, first: u8, len: usize) -> StreamRet {
        self.bytes.extend(text(first, len));
        StreamRet::Wrote(len)
    }
    fn take(&mut self, len: usize) -> StreamRet {
        StreamRet::Bytes(self.bytes.drain(..len).collect())
    }
}

impl Spec for Stream {
    type Op = StreamOp;
    type Ret = StreamRet;

    fn step(&mut self, op: &StreamOp) -> Option<StreamRet> {
        Some(match *op {
            StreamOp::Write(..) if !self.ends[0] => StreamRet::NoEnd,
            StreamOp::Read(_) if !self.ends[1] => StreamRet::NoEnd,
            StreamOp::Write(..) if self.closed => StreamRet::BrokenPipe,
            StreamOp::Write(first, len) => match self.capacity - self.bytes.len() {
                0 => return None,
                room => self.put(first, len.min(room)),
            },
            StreamOp::Read(_) if self.bytes.is_empty() && !self.closed => return None,
            StreamOp::Read(len) => self.take(len.min(self.bytes.len())),
            StreamOp::CloseWrite if !self.ends[0] => StreamRet::NoEnd,
            StreamOp::CloseWrite => {
                self.closed = true;
                StreamRet::Done
            }
            StreamOp::DropWriter | StreamOp::DropReader => {
                let end = usize::from(matches!(op, StreamOp::DropReader));
                if !std::mem::take(&mut self.ends[end]) {
                    return Some(StreamRet::NoEnd);
                }
                self.closed = true;
                StreamRet::Done
            }
            StreamOp::Nothing => StreamRet::Done,
        })
    }

    // "May accept only a prefix", and a read may return less than there is.
    fn resolve(&mut self, op: &StreamOp, seen: &StreamRet) -> Option<StreamRet> {
        let most = self.clone().step(op)?;
        Some(match (op, seen, most) {
            (StreamOp::Write(first, _), StreamRet::Wrote(count), StreamRet::Wrote(most))
                if (1..=most).contains(count) =>
            {
                self.put(*first, *count)
            }
            (StreamOp::Read(_), StreamRet::Bytes(some), StreamRet::Bytes(most))
                if !some.is_empty() && some.len() <= most.len() =>
            {
                self.take(some.len())
            }
            _ => self.step(op)?,
        })
    }

    fn dropped(&self, _: &StreamOp) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Stream {
    fn initial(rng: &mut Rng) -> Self {
        Self {
            bytes: VecDeque::new(),
            capacity: 1 + rng.below(5),
            closed: false,
            ends: [true; 2],
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> StreamOp {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> StreamOp {
        match (client, rng.below(30)) {
            (0, 0) => StreamOp::DropWriter,
            (0, 1) => StreamOp::CloseWrite,
            (0, _) => StreamOp::Write((serial * 8) as u8, 1 + rng.below(6)),
            (1, 0) => StreamOp::DropReader,
            (1, _) => StreamOp::Read(1 + rng.below(6)),
            _ => StreamOp::Nothing,
        }
    }
}

/// Takes an end for one call and puts it back, also if the call is dropped.
struct Lent<'a, E>(&'a Mutex<Option<E>>, Option<E>);
impl<'a, E> Lent<'a, E> {
    fn new(place: &'a Mutex<Option<E>>) -> Self {
        let end = place.lock().unwrap().take();
        Self(place, end)
    }
}
impl<E> Drop for Lent<'_, E> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = self.1.take();
    }
}

// Two clients do all the work.
const PAIR: ritsu_check::Effort = ritsu_check::Effort {
    loom_sizes: [(2, 1), (2, 2)],
    size: (2, 10),
    ..ritsu_check::Effort::PUSH
};

check!(pipe, Stream, lib => {
    use lib::{channel::pipe::{pipe, Reader, Writer}, io::{AsyncRead, AsyncWrite}};

    pub struct Real(Mutex<Option<Writer>>, Mutex<Option<Reader>>);
    impl Subject<Stream> for Real {
        fn new(initial: &Stream, _: &Ledger) -> Self {
            let (reader, writer) = pipe(initial.capacity);
            Self(Mutex::new(Some(writer)), Mutex::new(Some(reader)))
        }
        fn start<'a>(&'a self, op: &'a StreamOp) -> Call<'a, StreamRet> {
            Box::pin(async move {
                match *op {
                    StreamOp::Write(first, len) => {
                        let mut lent = Lent::new(&self.0);
                        let Some(writer) = &mut lent.1 else { return StreamRet::NoEnd };
                        writer.write(&text(first, len)).await
                            .map_or(StreamRet::BrokenPipe, StreamRet::Wrote)
                    }
                    StreamOp::Read(len) => {
                        let mut lent = Lent::new(&self.1);
                        let Some(reader) = &mut lent.1 else { return StreamRet::NoEnd };
                        let mut buffer = vec![0; len];
                        let count = reader.read(&mut buffer).await.expect("a pipe cannot fail to read");
                        buffer.truncate(count);
                        StreamRet::Bytes(buffer)
                    }
                    StreamOp::CloseWrite => {
                        let mut lent = Lent::new(&self.0);
                        let Some(writer) = &mut lent.1 else { return StreamRet::NoEnd };
                        writer.close_write().await.map_or(StreamRet::BrokenPipe, |()| StreamRet::Done)
                    }
                    StreamOp::DropWriter => {
                        let end = self.0.lock().unwrap().take();
                        end.map_or(StreamRet::NoEnd, |end| { drop(end); StreamRet::Done })
                    }
                    StreamOp::DropReader => {
                        let end = self.1.lock().unwrap().take();
                        end.map_or(StreamRet::NoEnd, |end| { drop(end); StreamRet::Done })
                    }
                    StreamOp::Nothing => StreamRet::Done,
                }
            })
        }
    }
} as Real, PAIR);
