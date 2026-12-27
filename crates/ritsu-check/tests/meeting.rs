//! Types at which tasks wait for each other or for an event: `ManualResetEvent`, `Event`,
//! `VersionedEvent`, `WaitQueue`, `AtomicWaker`, `Barrier`, `CountdownLatch`, `WaitGroup` and `Phaser`.
use ritsu_check::{
    check, Call, Change, Dropped, Generate, Held, Ledger, Line, Rng, Rule, Spec, Subject, CLIENTS,
};
use std::{collections::BTreeSet, sync::Mutex};

/// Waiting calls by their number, and those that were let go and did not return yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Crowd {
    waiting: BTreeSet<u32>,
    released: BTreeSet<u32>,
}

impl Crowd {
    /// Let everybody go and return their number.
    fn release(&mut self) -> usize {
        let count = self.waiting.len();
        self.released.append(&mut self.waiting);
        count
    }
    fn change(&mut self, change: Change, id: u32) {
        if change == Change::Joined {
            self.waiting.insert(id);
        } else {
            self.waiting.remove(&id);
            self.released.remove(&id);
        }
    }
}

/// Nobody goes first here, so a line only says whether a wait can end.
fn line(done: bool) -> Option<Line> {
    Some(Line {
        id: 0,
        units: if done { usize::MAX } else { 0 },
        needs: 1,
        rule: Rule::Fifo,
    })
}

macro_rules! one_start {
    ($spec:ident, $op:ident) => {
        impl Generate for $spec {
            fn initial(rng: &mut Rng) -> Self {
                Self::random(rng)
            }
            fn op(&self, rng: &mut Rng, serial: u32) -> $op {
                self.random_op(rng, serial)
            }
        }
    };
}

// --- ManualResetEvent -------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Gate {
    open: bool,
    crowd: Crowd,
}

#[derive(Clone, Copy, Debug)]
enum GateOp {
    Wait(u32),
    Set,
    Reset,
    IsSet,
}

impl Spec for Gate {
    type Op = GateOp;
    // Wait returns true.
    type Ret = bool;
    fn step(&mut self, op: &GateOp) -> Option<bool> {
        match op {
            GateOp::Wait(id) => self.can_pass(*id).then_some(true),
            GateOp::Set => {
                self.crowd.release();
                Some(!std::mem::replace(&mut self.open, true))
            }
            GateOp::Reset => Some(std::mem::replace(&mut self.open, false)),
            GateOp::IsSet => Some(self.open),
        }
    }
    fn dropped(&self, _: &GateOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &GateOp) -> Option<Line> {
        let GateOp::Wait(id) = op else { return None };
        line(self.can_pass(*id))
    }
    fn waiting(&mut self, change: Change, op: &GateOp, _: usize) -> bool {
        let GateOp::Wait(id) = op else { return true };
        self.crowd.change(change, *id);
        change != Change::Joined || !self.open
    }
}
impl Gate {
    // A set reaches all present waits, also if a reset follows at once.
    fn can_pass(&self, id: u32) -> bool {
        self.crowd.released.contains(&id) || (self.open && !self.crowd.waiting.contains(&id))
    }
    fn random(rng: &mut Rng) -> Self {
        Self {
            open: rng.chance(30),
            crowd: Crowd::default(),
        }
    }
    fn random_op(&self, rng: &mut Rng, serial: u32) -> GateOp {
        match rng.below(10) {
            0..=4 => GateOp::Wait(serial),
            5 | 6 => GateOp::Set,
            7 | 8 => GateOp::Reset,
            _ => GateOp::IsSet,
        }
    }
}
one_start!(Gate, GateOp);

check!(manual, Gate, lib => {
    pub struct Real(lib::sync::ManualResetEvent);
    impl Subject<Gate> for Real {
        fn new(initial: &Gate, _: &Ledger) -> Self {
            Self(lib::sync::ManualResetEvent::new(initial.open))
        }
        fn start<'a>(&'a self, op: &'a GateOp) -> Call<'a, bool> {
            Box::pin(async move {
                match op {
                    GateOp::Wait(_) => {
                        self.0.wait().await;
                        true
                    }
                    GateOp::Set => self.0.set(),
                    GateOp::Reset => self.0.reset(),
                    GateOp::IsSet => self.0.is_set(),
                }
            })
        }
    }
} as Real);

// --- Event ------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Bell(Crowd);

#[derive(Clone, Copy, Debug)]
enum BellOp {
    Listen(u32),
    NotifyAll,
}

impl Spec for Bell {
    type Op = BellOp;
    // The number of listeners that a notification reached.
    type Ret = usize;
    fn step(&mut self, op: &BellOp) -> Option<usize> {
        match op {
            BellOp::Listen(id) => self.0.released.contains(id).then_some(0),
            BellOp::NotifyAll => Some(self.0.release()),
        }
    }
    fn dropped(&self, _: &BellOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &BellOp) -> Option<Line> {
        let BellOp::Listen(id) = op else { return None };
        line(self.0.released.contains(id))
    }
    fn waiting(&mut self, change: Change, op: &BellOp, _: usize) -> bool {
        if let BellOp::Listen(id) = op {
            self.0.change(change, *id);
        }
        true
    }
}
impl Bell {
    fn random(_: &mut Rng) -> Self {
        Self(Crowd::default())
    }
    fn random_op(&self, rng: &mut Rng, serial: u32) -> BellOp {
        if rng.chance(65) {
            BellOp::Listen(serial)
        } else {
            BellOp::NotifyAll
        }
    }
}
one_start!(Bell, BellOp);

check!(event, Bell, lib => {
    pub struct Real(lib::sync::Event);
    impl Subject<Bell> for Real {
        fn new(_: &Bell, _: &Ledger) -> Self {
            Self(lib::sync::Event::new())
        }
        fn start<'a>(&'a self, op: &'a BellOp) -> Call<'a, usize> {
            Box::pin(async move {
                match op {
                    BellOp::Listen(_) => {
                        self.0.listen().await;
                        0
                    }
                    BellOp::NotifyAll => self.0.notify_all(),
                }
            })
        }
    }
} as Real);

// --- Barrier ----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Meeting {
    target: usize,
    crowd: Crowd,
}

impl Spec for Meeting {
    // Its number.
    type Op = u32;
    // Whether it was the last to arrive.
    type Ret = bool;
    fn step(&mut self, id: &u32) -> Option<bool> {
        if self.crowd.released.contains(id) {
            return Some(false);
        }
        self.completes(*id).then(|| {
            self.crowd.release();
            true
        })
    }
    fn dropped(&self, _: &u32) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, id: &u32) -> Option<Line> {
        line(self.crowd.released.contains(id) || self.completes(*id))
    }
    fn waiting(&mut self, change: Change, id: &u32, _: usize) -> bool {
        let possible = change != Change::Joined || !self.completes(*id);
        self.crowd.change(change, *id);
        possible
    }
}
impl Meeting {
    fn completes(&self, id: u32) -> bool {
        !self.crowd.waiting.contains(&id) && self.crowd.waiting.len() + 1 == self.target
    }
    fn random(rng: &mut Rng) -> Self {
        Self {
            target: 1 + rng.below(4),
            crowd: Crowd::default(),
        }
    }
    fn random_op(&self, _: &mut Rng, serial: u32) -> u32 {
        serial
    }
}
one_start!(Meeting, u32);

check!(barrier, Meeting, lib => {
    pub struct Real(lib::sync::Barrier);
    impl Subject<Meeting> for Real {
        fn new(initial: &Meeting, _: &Ledger) -> Self {
            Self(lib::sync::Barrier::new(initial.target))
        }
        fn start<'a>(&'a self, _: &'a u32) -> Call<'a, bool> {
            Box::pin(async move { self.0.wait().await.is_leader() })
        }
    }
} as Real);

// --- CountdownLatch and WaitGroup ---------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Work {
    left: usize,
    // Workers that somebody still holds.
    held: usize,
    crowd: Crowd,
}

#[derive(Clone, Copy, Debug)]
enum WorkOp {
    Wait(u32),
    /// Group only.
    Start,
    Finish,
    Remaining,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkRet {
    Done,
    Count(usize),
    // Whether this call opened the latch.
    Opened(bool),
}

impl Work {
    fn finish(&mut self) -> bool {
        let last = self.left == 1;
        self.left = self.left.saturating_sub(1);
        if last {
            self.crowd.release();
        }
        last
    }
    // The first zero lets a wait go. Later work does not hold it back.
    fn can_pass(&self, id: u32) -> bool {
        self.crowd.released.contains(&id) || (self.left == 0 && !self.crowd.waiting.contains(&id))
    }
    fn line(&self, op: &WorkOp) -> Option<Line> {
        let WorkOp::Wait(id) = op else { return None };
        line(self.can_pass(*id))
    }
    fn change(&mut self, change: Change, op: &WorkOp) -> bool {
        let WorkOp::Wait(id) = op else { return true };
        self.crowd.change(change, *id);
        change != Change::Joined || self.left > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Latch(Work);

impl Spec for Latch {
    type Op = WorkOp;
    type Ret = WorkRet;
    fn step(&mut self, op: &WorkOp) -> Option<WorkRet> {
        match op {
            WorkOp::Wait(id) => self.0.can_pass(*id).then_some(WorkRet::Done),
            WorkOp::Start | WorkOp::Finish => Some(WorkRet::Opened(self.0.finish())),
            WorkOp::Remaining => Some(WorkRet::Count(self.0.left)),
        }
    }
    fn dropped(&self, _: &WorkOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &WorkOp) -> Option<Line> {
        self.0.line(op)
    }
    fn waiting(&mut self, change: Change, op: &WorkOp, _: usize) -> bool {
        self.0.change(change, op)
    }
}
impl Latch {
    fn random(rng: &mut Rng) -> Self {
        Self(Work {
            left: rng.below(5),
            held: 0,
            crowd: Crowd::default(),
        })
    }
    fn random_op(&self, rng: &mut Rng, serial: u32) -> WorkOp {
        match rng.below(8) {
            0..=3 => WorkOp::Wait(serial),
            4..=6 => WorkOp::Finish,
            _ => WorkOp::Remaining,
        }
    }
}
one_start!(Latch, WorkOp);

check!(latch, Latch, lib => {
    pub struct Real(lib::sync::CountdownLatch);
    impl Subject<Latch> for Real {
        fn new(initial: &Latch, _: &Ledger) -> Self {
            Self(lib::sync::CountdownLatch::new(initial.0.left))
        }
        fn start<'a>(&'a self, op: &'a WorkOp) -> Call<'a, WorkRet> {
            Box::pin(async move {
                match op {
                    WorkOp::Wait(_) => {
                        self.0.wait().await;
                        WorkRet::Done
                    }
                    WorkOp::Start | WorkOp::Finish => WorkRet::Opened(self.0.count_down()),
                    WorkOp::Remaining => WorkRet::Count(self.0.remaining()),
                }
            })
        }
    }
} as Real);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Group(Work);

impl Spec for Group {
    type Op = WorkOp;
    type Ret = WorkRet;
    fn step(&mut self, op: &WorkOp) -> Option<WorkRet> {
        match op {
            WorkOp::Wait(id) => self.0.can_pass(*id).then_some(WorkRet::Done),
            WorkOp::Start => {
                self.0.left += 1;
                self.0.held += 1;
                Some(WorkRet::Done)
            }
            // It waits for a worker that somebody started, see Held.
            WorkOp::Finish => {
                self.0.held = self.0.held.checked_sub(1)?;
                self.0.finish();
                Some(WorkRet::Done)
            }
            WorkOp::Remaining => Some(WorkRet::Count(self.0.left)),
        }
    }
    fn dropped(&self, _: &WorkOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &WorkOp) -> Option<Line> {
        self.0.line(op)
    }
    fn waiting(&mut self, change: Change, op: &WorkOp, _: usize) -> bool {
        self.0.change(change, op)
    }
}
impl Group {
    fn random(_: &mut Rng) -> Self {
        Self(Work {
            left: 0,
            held: 0,
            crowd: Crowd::default(),
        })
    }
    fn random_op(&self, rng: &mut Rng, serial: u32) -> WorkOp {
        match rng.below(12) {
            0..=3 => WorkOp::Wait(serial),
            4..=7 => WorkOp::Start,
            8..=10 => WorkOp::Finish,
            _ => WorkOp::Remaining,
        }
    }
}
one_start!(Group, WorkOp);

check!(group, Group, lib => {
    pub struct Real {
        held: Held<lib::sync::Worker>,
        group: lib::sync::WaitGroup,
    }
    impl Subject<Group> for Real {
        fn new(_: &Group, _: &Ledger) -> Self {
            Self { held: Held::default(), group: lib::sync::WaitGroup::new() }
        }
        fn start<'a>(&'a self, op: &'a WorkOp) -> Call<'a, WorkRet> {
            Box::pin(async move {
                match op {
                    WorkOp::Wait(_) => self.group.wait().await,
                    WorkOp::Start => self.held.put(self.group.worker()),
                    WorkOp::Finish => self.held.take().await.done(),
                    WorkOp::Remaining => return WorkRet::Count(self.group.remaining()),
                }
                WorkRet::Done
            })
        }
    }
} as Real);

// --- Phaser and VersionedEvent, where each client owns a part --------------------------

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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Phases {
    phase: u64,
    // None without a party, then the phase in which it arrived.
    seats: [Option<Option<u64>>; CLIENTS],
}

#[derive(Clone, Copy, Debug)]
enum PhaseOp {
    Join(usize),
    Arrive(usize),
    Leave(usize),
    Phase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhaseRet {
    Done,
    Entered(Option<u64>),
    NoParty,
}

impl Phases {
    fn arrived(&self) -> usize {
        let here = |seat: &&Option<Option<u64>>| **seat == Some(Some(self.phase));
        self.seats.iter().filter(here).count()
    }
    // Everybody who is left has arrived.
    fn complete(&mut self) {
        if self.arrived() == self.seats.iter().flatten().count() {
            self.phase += 1;
        }
    }
}

impl Spec for Phases {
    type Op = PhaseOp;
    type Ret = PhaseRet;
    fn step(&mut self, op: &PhaseOp) -> Option<PhaseRet> {
        Some(match *op {
            PhaseOp::Phase => PhaseRet::Entered(Some(self.phase)),
            // A client that has a party keeps it.
            PhaseOp::Join(client) => {
                self.seats[client].get_or_insert(None);
                PhaseRet::Done
            }
            PhaseOp::Leave(client) => {
                if self.seats[client].take().is_none() {
                    return Some(PhaseRet::NoParty);
                }
                self.complete();
                PhaseRet::Done
            }
            PhaseOp::Arrive(client) => {
                let Some(seat) = self.seats[client] else {
                    return Some(PhaseRet::NoParty);
                };
                let mut next = self.clone();
                if seat.is_none() {
                    next.seats[client] = Some(Some(self.phase));
                    next.complete();
                }
                if next.seats[client] == Some(Some(next.phase)) {
                    return None;
                }
                next.seats[client] = Some(None);
                *self = next;
                PhaseRet::Entered(Some(self.phase))
            }
        })
    }
    // The arrival stays, but that happened when the call began to wait.
    fn dropped(&self, _: &PhaseOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &PhaseOp) -> Option<Line> {
        matches!(op, PhaseOp::Arrive(_)).then(|| line(self.clone().step(op).is_some()))?
    }
    fn waiting(&mut self, change: Change, op: &PhaseOp, _: usize) -> bool {
        let (Change::Joined, PhaseOp::Arrive(client)) = (change, op) else {
            return true;
        };
        let waits = self.clone().step(op).is_none();
        if self.seats[*client] == Some(None) {
            self.seats[*client] = Some(Some(self.phase));
        }
        waits
    }
}
impl Generate for Phases {
    fn initial(_: &mut Rng) -> Self {
        Self {
            phase: 0,
            seats: [None; CLIENTS],
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> PhaseOp {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, _: u32, client: usize) -> PhaseOp {
        match rng.below(10) {
            0..=2 => PhaseOp::Join(client),
            3..=7 => PhaseOp::Arrive(client),
            8 => PhaseOp::Leave(client),
            _ => PhaseOp::Phase,
        }
    }
}

check!(phaser, Phases, lib => {
    pub struct Real {
        parties: [Mutex<Option<lib::sync::Party>>; CLIENTS],
        phaser: lib::sync::Phaser,
    }
    impl Subject<Phases> for Real {
        fn new(_: &Phases, _: &Ledger) -> Self {
            Self {
                parties: [const { Mutex::new(None) }; CLIENTS],
                phaser: lib::sync::Phaser::new(),
            }
        }
        fn start<'a>(&'a self, op: &'a PhaseOp) -> Call<'a, PhaseRet> {
            Box::pin(async move {
                match *op {
                    PhaseOp::Phase => PhaseRet::Entered(Some(self.phaser.phase())),
                    PhaseOp::Join(client) => {
                        let mut lent = Lent::new(&self.parties[client]);
                        if lent.1.is_none() {
                            lent.1 = self.phaser.register();
                        }
                        PhaseRet::Done
                    }
                    PhaseOp::Leave(client) => {
                        let party = self.parties[client].lock().unwrap().take();
                        party.map_or(PhaseRet::NoParty, |party| {
                            party.deregister();
                            PhaseRet::Done
                        })
                    }
                    PhaseOp::Arrive(client) => {
                        let mut lent = Lent::new(&self.parties[client]);
                        let Some(party) = &mut lent.1 else { return PhaseRet::NoParty };
                        PhaseRet::Entered(party.arrive_and_wait().await)
                    }
                }
            })
        }
    }
} as Real);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Versions {
    version: u64,
    closed: bool,
    seen: [u64; CLIENTS],
}

#[derive(Clone, Copy, Debug)]
enum VersionOp {
    Notify,
    Changed(usize),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VersionRet {
    Version(Option<u64>),
    First(bool),
}

impl Spec for Versions {
    type Op = VersionOp;
    type Ret = VersionRet;
    fn step(&mut self, op: &VersionOp) -> Option<VersionRet> {
        Some(match *op {
            VersionOp::Notify if self.closed => VersionRet::Version(None),
            VersionOp::Notify => {
                self.version += 1;
                VersionRet::Version(Some(self.version))
            }
            VersionOp::Changed(client) if self.seen[client] < self.version => {
                self.seen[client] = self.version;
                VersionRet::Version(Some(self.version))
            }
            VersionOp::Changed(_) if self.closed => VersionRet::Version(None),
            VersionOp::Changed(_) => return None,
            VersionOp::Close => VersionRet::First(!std::mem::replace(&mut self.closed, true)),
        })
    }
    fn dropped(&self, _: &VersionOp) -> Dropped {
        Dropped::NoEffect
    }
}
impl Generate for Versions {
    fn initial(_: &mut Rng) -> Self {
        Self {
            version: 0,
            closed: false,
            seen: [0; CLIENTS],
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> VersionOp {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, _: u32, client: usize) -> VersionOp {
        match rng.below(20) {
            0..=7 => VersionOp::Notify,
            8..=18 => VersionOp::Changed(client),
            _ => VersionOp::Close,
        }
    }
}

check!(versioned, Versions, lib => {
    use lib::primitives::{VersionListener, VersionedEvent};
    pub struct Real {
        listeners: [Mutex<Option<VersionListener>>; CLIENTS],
        event: VersionedEvent,
    }
    impl Subject<Versions> for Real {
        fn new(_: &Versions, _: &Ledger) -> Self {
            let event = VersionedEvent::new();
            let listeners = std::array::from_fn(|_| Mutex::new(Some(event.subscribe())));
            Self { listeners, event }
        }
        fn start<'a>(&'a self, op: &'a VersionOp) -> Call<'a, VersionRet> {
            Box::pin(async move {
                match *op {
                    VersionOp::Notify => VersionRet::Version(self.event.notify()),
                    VersionOp::Changed(client) => {
                        let mut lent = Lent::new(&self.listeners[client]);
                        let listener = lent.1.as_mut().expect("one call for each client");
                        VersionRet::Version(listener.changed().await)
                    }
                    VersionOp::Close => VersionRet::First(self.event.close()),
                }
            })
        }
    }
} as Real);

// --- WaitQueue and AtomicWaker --------------------------------------------------------

/// Listeners in the order in which they came.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Listeners {
    waiting: Vec<u32>,
    released: BTreeSet<u32>,
}

#[derive(Clone, Copy, Debug)]
enum QueueOp {
    Register(u32),
    WakeOne,
    WakeAll,
    Len,
}

impl Spec for Listeners {
    type Op = QueueOp;
    // The number of listeners that were woken or are there.
    type Ret = usize;
    fn step(&mut self, op: &QueueOp) -> Option<usize> {
        let count = match op {
            QueueOp::Register(id) => return self.released.contains(id).then_some(0),
            QueueOp::Len => return Some(self.waiting.len()),
            QueueOp::WakeOne => self.waiting.len().min(1),
            QueueOp::WakeAll => self.waiting.len(),
        };
        self.released.extend(self.waiting.drain(..count));
        Some(count)
    }
    // A selected listener that is dropped takes its wake with it.
    fn dropped(&self, _: &QueueOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &QueueOp) -> Option<Line> {
        let QueueOp::Register(id) = op else {
            return None;
        };
        line(self.released.contains(id))
    }
    fn waiting(&mut self, change: Change, op: &QueueOp, _: usize) -> bool {
        if let QueueOp::Register(id) = op {
            if change == Change::Joined {
                self.waiting.push(*id);
            } else {
                self.waiting.retain(|other| other != id);
                self.released.remove(id);
            }
        }
        true
    }
}
impl Listeners {
    fn random(_: &mut Rng) -> Self {
        Self {
            waiting: Vec::new(),
            released: BTreeSet::new(),
        }
    }
    fn random_op(&self, rng: &mut Rng, serial: u32) -> QueueOp {
        match rng.below(10) {
            0..=4 => QueueOp::Register(serial),
            5..=7 => QueueOp::WakeOne,
            8 => QueueOp::WakeAll,
            _ => QueueOp::Len,
        }
    }
}
one_start!(Listeners, QueueOp);

check!(queue, Listeners, lib => {
    pub struct Real(lib::internal::WaitQueue);
    impl Subject<Listeners> for Real {
        fn new(_: &Listeners, _: &Ledger) -> Self {
            Self(lib::internal::WaitQueue::new())
        }
        fn start<'a>(&'a self, op: &'a QueueOp) -> Call<'a, usize> {
            Box::pin(async move {
                match op {
                    QueueOp::Register(_) => {
                        self.0.register().await;
                        0
                    }
                    QueueOp::WakeOne => usize::from(self.0.wake_one()),
                    QueueOp::WakeAll => self.0.wake_all(),
                    QueueOp::Len => self.0.len(),
                }
            })
        }
    }
} as Real);

/// A flag with one waiting task, written by hand around the waker as its
/// documentation says: register, then look at the flag.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Flag(bool);

#[derive(Clone, Copy, Debug)]
enum FlagOp {
    Raise,
    /// Client 0 only. Waits for the flag and lowers it.
    Take,
}

impl Spec for Flag {
    type Op = FlagOp;
    type Ret = ();
    fn step(&mut self, op: &FlagOp) -> Option<()> {
        match op {
            FlagOp::Raise => self.0 = true,
            FlagOp::Take => std::mem::take(&mut self.0).then_some(())?,
        }
        Some(())
    }
    fn dropped(&self, _: &FlagOp) -> Dropped {
        Dropped::NoEffect
    }
}
impl Generate for Flag {
    fn initial(_: &mut Rng) -> Self {
        Self(false)
    }
    fn op(&self, _: &mut Rng, _: u32) -> FlagOp {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, _: &mut Rng, _: u32, client: usize) -> FlagOp {
        if client == 0 {
            FlagOp::Take
        } else {
            FlagOp::Raise
        }
    }
}

check!(waker, Flag, lib => {
    use std::{sync::atomic::{AtomicBool, Ordering::SeqCst}, task::Poll};
    // Loom does not see the flag. It explores the lock of the waker.
    pub struct Real(AtomicBool, lib::internal::AtomicWaker);
    impl Subject<Flag> for Real {
        fn new(_: &Flag, _: &Ledger) -> Self {
            Self(AtomicBool::new(false), lib::internal::AtomicWaker::new())
        }
        fn start<'a>(&'a self, op: &'a FlagOp) -> Call<'a, ()> {
            Box::pin(async move {
                if matches!(op, FlagOp::Raise) {
                    self.0.store(true, SeqCst);
                    return self.1.wake();
                }
                std::future::poll_fn(|cx| {
                    self.1.register(cx.waker());
                    if self.0.swap(false, SeqCst) {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
            })
        }
    }
} as Real);
