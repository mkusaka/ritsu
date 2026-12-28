//! The specification of the units of a scope: strict order, also among calls of different sizes.
//! A room whose parts keep free units has the same one. So no unit is lost or doubled, and one is
//! refused only if at some moment of the call none was free.
use ritsu_check::{
    check, Call, Dropped, Generate, Held, Kept, Ledger, Line, Rng, Rule, Spec, Subject,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Units {
    most: usize,
    free: usize,
    closed: bool,
    // What was taken, in the order in which this test gives it back.
    held: Vec<usize>,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Take(usize),
    TryTake(usize),
    // At one of the parts. Without them it is the same as the others.
    TryTakeAt(usize),
    GiveBack,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Taken,
    Refused,
    Closed,
    TooLarge,
    Gave(usize),
    Done,
}

/// The parts of the second subject.
const PARTS: usize = 2;

impl Op {
    fn units(self) -> usize {
        match self {
            Op::Take(units) | Op::TryTake(units) => units,
            _ => 1,
        }
    }
}

impl Spec for Units {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Take(units) if units > self.most => Ret::TooLarge,
            Op::Take(_) if self.closed => Ret::Closed,
            Op::Take(_) | Op::TryTake(_) | Op::TryTakeAt(_)
                if !self.closed && op.units() <= self.free =>
            {
                let units = op.units();
                self.free -= units;
                self.held.push(units);
                Ret::Taken
            }
            Op::Take(_) => return None,
            Op::TryTake(_) | Op::TryTakeAt(_) => Ret::Refused,
            Op::GiveBack if self.held.is_empty() => return None,
            Op::GiveBack => {
                let units = self.held.remove(0);
                self.free += units;
                Ret::Gave(units)
            }
            Op::Close => {
                self.closed = true;
                Ret::Done
            }
        })
    }

    // Which one is given back is a matter of this test.
    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        if let (Op::GiveBack, Ret::Gave(units)) = (op, seen) {
            let place = self.held.iter().position(|held| held == units)?;
            self.free += self.held.remove(place);
            return Some(*seen);
        }
        self.step(op)
    }

    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }

    // The units that it was given, and no more.
    fn kept(&self, _: &Op) -> Kept {
        Kept::HoldsItsShare
    }

    fn line(&self, op: &Op) -> Option<Line> {
        let needs = match *op {
            Op::Take(units) if units <= self.most => units,
            Op::TryTake(_) | Op::TryTakeAt(_) => op.units(),
            _ => return None,
        };
        Some(Line {
            id: 0,
            units: if self.closed { usize::MAX } else { self.free },
            needs,
            rule: Rule::Fifo,
        })
    }

    fn set_aside(&self, op: &Op) -> Option<Ret> {
        matches!(op, Op::TryTake(_) | Op::TryTakeAt(_)).then_some(Ret::Refused)
    }
}

impl Generate for Units {
    fn initial(rng: &mut Rng) -> Self {
        let most = 1 + rng.below(4);
        Self {
            most,
            free: most,
            closed: false,
            held: Vec::new(),
        }
    }
    fn op(&self, rng: &mut Rng, _: u32) -> Op {
        // One more than there can be is an error at once.
        let beyond = usize::from(rng.below(8) == 0);
        let units = 1 + rng.below(self.most + beyond);
        match rng.below(20) {
            0..=8 => Op::Take(units),
            9 | 10 => Op::TryTake(units.min(self.most)),
            11 | 12 => Op::TryTakeAt(rng.below(PARTS)),
            13..=18 => Op::GiveBack,
            _ => Op::Close,
        }
    }
}

check!(room, Units, lib = [ritsu_core_proto, ritsu_core_loom, ritsu_core_shuttle] => {
    use lib::room::{NoRoom, Room};

    pub struct Real {
        held: Held<usize>,
        room: Arc<Room>,
    }
    impl Subject<Units> for Real {
        fn new(initial: &Units, _: &Ledger) -> Self {
            Self { held: Held::default(), room: Arc::new(Room::new(initial.most)) }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Take(units) => match self.room.take(units).await {
                        Ok(()) => {
                            self.held.put(units);
                            Ret::Taken
                        }
                        Err(NoRoom::Closed) => Ret::Closed,
                        Err(NoRoom::TooLarge) => Ret::TooLarge,
                        Err(NoRoom::Late) => unreachable!("a room has no time"),
                    },
                    Op::TryTake(units) if self.room.try_take(units) => {
                        self.held.put(units);
                        Ret::Taken
                    }
                    Op::TryTakeAt(part) if part < PARTS && self.room.try_take(1) => {
                        self.held.put(1);
                        Ret::Taken
                    }
                    Op::TryTake(_) | Op::TryTakeAt(_) => Ret::Refused,
                    Op::GiveBack => {
                        let units = self.held.take().await;
                        self.room.give_back(units).run();
                        Ret::Gave(units)
                    }
                    Op::Close => {
                        self.room.close().run();
                        Ret::Done
                    }
                }
            })
        }
    }
} as Real);

check!(room_with_stock, Units, lib = [ritsu_core_proto, ritsu_core_loom, ritsu_core_shuttle] => {
    use lib::room::{NoRoom, Room};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    pub struct Real {
        held: Held<usize>,
        room: Arc<Room>,
        next: AtomicUsize,
    }
    impl Subject<Units> for Real {
        fn new(initial: &Units, _: &Ledger) -> Self {
            Self { held: Held::default(), room: Arc::new(Room::with_batch(initial.most, PARTS, 2)), next: AtomicUsize::new(0) }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Take(units) => match self.room.take(units).await {
                        Ok(()) => {
                            self.held.put(units);
                            Ret::Taken
                        }
                        Err(NoRoom::Closed) => Ret::Closed,
                        Err(NoRoom::TooLarge) => Ret::TooLarge,
                        Err(NoRoom::Late) => unreachable!("a room has no time"),
                    },
                    Op::TryTake(units) if self.room.try_take(units) => {
                        self.held.put(units);
                        Ret::Taken
                    }
                    Op::TryTakeAt(part) if self.room.try_take_at(part) => {
                        self.held.put(1);
                        Ret::Taken
                    }
                    Op::TryTake(_) | Op::TryTakeAt(_) => Ret::Refused,
                    Op::GiveBack => {
                        let units = self.held.take().await;
                        if units == 1 {
                            self.room.give_back_at(self.next.fetch_add(1, Relaxed) % PARTS).run();
                        } else {
                            self.room.give_back(units).run();
                        }
                        Ret::Gave(units)
                    }
                    Op::Close => {
                        self.room.close().run();
                        Ret::Done
                    }
                }
            })
        }
    }
} as Real);
