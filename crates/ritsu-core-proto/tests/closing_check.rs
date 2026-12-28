//! The specification of the end of a runtime: who is refused, who is waited for and who is
//! cancelled. The rolls have locks of their own here. tests/runtime_shuttle.rs has the workers.
use ritsu_check::{check, Call, Dropped, Effort, Generate, Ledger, Payload, Rng, Spec, Subject};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

const WORKERS: usize = 2;
/// The numbers of tasks are below this.
const SWEEP: u32 = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Ending {
    refuses: [bool; WORKERS],
    ended: [bool; WORKERS],
    pinned_gone: [bool; WORKERS],
    /// By their number, with the worker that lists them.
    inside: BTreeMap<u32, usize>,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Enter(u32, usize),
    /// Work of the runtime itself comes and goes. Meanwhile it may hold up whoever waits, and it
    /// must wake them.
    Sweep(u32, usize),
    /// The oldest one that this client let in ends.
    Leave,
    /// One step of the refusal.
    Refuse(usize),
    PinnedGone(usize),
    /// Wait until nothing is left.
    Done,
    /// All that a worker has to cancel, taken in portions of this size. After its end only.
    Cancel(usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ret {
    Entered,
    Refused,
    Left(Option<u32>),
    Ok,
    /// Listed when the worker ended, and not gone since.
    Cancelled(BTreeSet<u32>),
}

impl Spec for Ending {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Enter(_, worker) if self.refuses[worker] => Ret::Refused,
            Op::Enter(id, worker) => {
                self.inside.insert(id, worker);
                Ret::Entered
            }
            Op::Sweep(_, worker) if self.ended[worker] => Ret::Refused,
            Op::Sweep(..) => Ret::Entered,
            Op::Leave => return self.resolve(op, &Ret::Left(None)),
            Op::Refuse(worker) => {
                self.refuses[worker] = true;
                Ret::Ok
            }
            Op::PinnedGone(worker) => {
                self.pinned_gone[worker] = true;
                Ret::Ok
            }
            Op::Done => {
                let closed = self.refuses == [true; WORKERS] && self.pinned_gone == [true; WORKERS];
                return (closed && self.inside.is_empty()).then_some(Ret::Ok);
            }
            Op::Cancel(worker, _) => {
                (self.refuses[worker], self.ended[worker]) = (true, true);
                let here = self.inside.iter().filter(|(_, at)| **at == worker);
                Ret::Cancelled(here.map(|(id, _)| *id).collect())
            }
        })
    }

    // Which one leaves is known to its client only.
    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        match (op, seen) {
            (Op::Leave, Ret::Left(None)) => Some(Ret::Left(None)),
            (Op::Leave, Ret::Left(Some(id))) => self.inside.remove(id).map(|_| seen.clone()),
            _ => self.step(op),
        }
    }

    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Ending {
    fn initial(_: &mut Rng) -> Self {
        Self::default()
    }
    fn op(&self, rng: &mut Rng, serial: u32) -> Op {
        let worker = rng.below(WORKERS);
        match rng.below(16) {
            0..=3 => Op::Enter(serial, worker),
            4 => Op::Sweep(serial, worker),
            5..=8 => Op::Leave,
            9 | 10 => Op::Refuse(worker),
            11 | 12 => Op::PinnedGone(worker),
            13 | 14 => Op::Done,
            _ => Op::Cancel(worker, 1 + rng.below(3)),
        }
    }
}

check!(closing, Ending, lib = [ritsu_core_proto, ritsu_core_loom, ritsu_core_shuttle] => {
    use lib::closing::{done, Alone, Bell, Kind, Rolls};
    use std::sync::Arc;

    pub struct Real {
        rolls: Alone<Arc<Payload>>,
        bell: Bell,
        inside: Mutex<Vec<(u32, usize, u32)>>,
        ledger: Ledger,
    }
    impl Subject<Ending> for Real {
        fn new(_: &Ending, ledger: &Ledger) -> Self {
            Self {
                rolls: Alone::new(WORKERS),
                bell: Bell::default(),
                inside: Mutex::default(),
                ledger: ledger.clone(),
            }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Enter(id, worker) => {
                        let member = Arc::new(self.ledger.payload(id));
                        match self.rolls.with(worker, |roll| roll.admit(member, Kind::Task)) {
                            Ok(place) => {
                                self.inside.lock().unwrap().push((id, worker, place));
                                Ret::Entered
                            }
                            Err(_) => Ret::Refused,
                        }
                    }
                    Op::Sweep(id, worker) => {
                        let member = Arc::new(self.ledger.payload(id + SWEEP));
                        let place = self.rolls.with(worker, |roll| roll.admit(member, Kind::Sweep));
                        let Ok(place) = place else { return Ret::Refused };
                        let (member, toll) = self.rolls.with(worker, |roll| roll.leave(place));
                        assert_eq!(member.expect("it is listed").value, id + SWEEP);
                        self.bell.ring(toll);
                        Ret::Entered
                    }
                    Op::Leave => {
                        let first = {
                            let mut inside = self.inside.lock().unwrap();
                            (!inside.is_empty()).then(|| inside.remove(0))
                        };
                        let Some((id, worker, place)) = first else { return Ret::Left(None) };
                        let (member, toll) = self.rolls.with(worker, |roll| roll.leave(place));
                        assert_eq!(member.expect("it is listed").value, id);
                        self.bell.ring(toll);
                        Ret::Left(Some(id))
                    }
                    Op::Refuse(worker) => {
                        self.bell.ring(self.rolls.with(worker, |roll| roll.refuse()));
                        Ret::Ok
                    }
                    Op::PinnedGone(worker) => {
                        self.bell.ring(self.rolls.with(worker, |roll| roll.tell_pinned_gone()));
                        Ret::Ok
                    }
                    Op::Done => {
                        done(&self.rolls, &self.bell).await;
                        Ret::Ok
                    }
                    Op::Cancel(worker, most) => {
                        // One look at all of them. The portions of a worker are in runtime.rs.
                        let (toll, found) = self.rolls.with(worker, |roll| {
                            let toll = roll.end();
                            let (mut found, mut last) = (BTreeSet::new(), None);
                            loop {
                                let portion = roll.portion(last, most);
                                assert!(portion.len() <= most);
                                let Some((place, _)) = portion.last() else { break };
                                last = Some(*place);
                                let ids = portion.iter().map(|(_, member)| member.value);
                                found.extend(ids.filter(|id| *id < SWEEP));
                            }
                            (toll, found)
                        });
                        self.bell.ring(toll);
                        Ret::Cancelled(found)
                    }
                }
            })
        }
    }
} as Real, Effort { loom_sizes: [(3, 1), (2, 2)], ..Effort::PUSH });
