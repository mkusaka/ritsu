//! The specification of the time limit of a scope: who is stopped by its end, who is refused after
//! it, and who is named. The end is a call here. tests/scope_time.rs has the clock.
use ritsu_check::{check, Call, Dropped, Effort, Generate, Ledger, Payload, Rng, Spec, Subject};
use std::{collections::BTreeSet, sync::Mutex};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Members {
    over: bool,
    inside: BTreeSet<u32>,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Enter(u32),
    /// The oldest one that this client let in ends.
    Leave,
    /// The timer fires.
    End,
    /// Members that have to be stopped, behind this one and at most so many.
    Portion(Option<u32>, usize),
    /// Wait for the end.
    Over,
    /// Who is still there after the end.
    Overdue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ret {
    Entered,
    TooLate,
    Left(Option<u32>),
    Ended,
    ToStop(Vec<u32>),
    Over,
    Named(BTreeSet<u32>),
}

impl Spec for Members {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Enter(_) if self.over => Ret::TooLate,
            Op::Enter(id) => {
                self.inside.insert(id);
                Ret::Entered
            }
            Op::Leave => return self.resolve(op, &Ret::Left(None)),
            Op::End => {
                self.over = true;
                Ret::Ended
            }
            Op::Portion(last, most) => {
                let behind = |id: &u32| last.is_none_or(|last| *id > last);
                let members = self.inside.iter().copied().filter(behind);
                Ret::ToStop(members.take(most).collect())
            }
            Op::Over if !self.over => return None,
            Op::Over => Ret::Over,
            Op::Overdue if !self.over => Ret::Named(BTreeSet::new()),
            Op::Overdue => Ret::Named(self.inside.clone()),
        })
    }

    // Which one leaves is known to its client only.
    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        match (op, seen) {
            (Op::Leave, Ret::Left(None)) => Some(Ret::Left(None)),
            (Op::Leave, Ret::Left(Some(id))) => self.inside.remove(id).then(|| seen.clone()),
            _ => self.step(op),
        }
    }

    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Members {
    fn initial(_: &mut Rng) -> Self {
        Self::default()
    }
    fn op(&self, rng: &mut Rng, serial: u32) -> Op {
        match rng.below(16) {
            0..=4 => Op::Enter(serial),
            5 => {
                let last = (serial > 0 && rng.below(3) > 0).then(|| rng.below(serial as usize));
                Op::Portion(last.map(|last| last as u32), 1 + rng.below(3))
            }
            6..=9 => Op::Leave,
            10 => Op::End,
            11..=13 => Op::Over,
            _ => Op::Overdue,
        }
    }
}

check!(term, Members, lib = [ritsu_core_proto, ritsu_core_loom, ritsu_core_shuttle] => {
    use lib::term::Term;
    use std::sync::Arc;

    pub struct Real {
        term: Arc<Term<Arc<Payload>>>,
        inside: Mutex<Vec<u32>>,
        ledger: Ledger,
    }
    fn ids(members: Vec<Arc<Payload>>) -> BTreeSet<u32> {
        members.iter().map(|member| member.value).collect()
    }
    impl Subject<Members> for Real {
        fn new(_: &Members, ledger: &Ledger) -> Self {
            Self { term: Arc::default(), inside: Mutex::default(), ledger: ledger.clone() }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                match *op {
                    Op::Enter(id) => {
                        let member = Arc::new(self.ledger.payload(id));
                        if self.term.enter(id as usize, member).is_err() {
                            return Ret::TooLate;
                        }
                        self.inside.lock().unwrap().push(id);
                        Ret::Entered
                    }
                    Op::Leave => {
                        let id = {
                            let mut inside = self.inside.lock().unwrap();
                            (!inside.is_empty()).then(|| inside.remove(0))
                        };
                        if let Some(id) = id {
                            let member = self.term.leave(id as usize).expect("it is inside");
                            assert_eq!(member.value, id);
                        }
                        Ret::Left(id)
                    }
                    Op::End => {
                        self.term.end().into_values().for_each(std::task::Waker::wake);
                        Ret::Ended
                    }
                    Op::Portion(last, most) => {
                        let members = self.term.portion(last.map(|last| last as usize), most);
                        Ret::ToStop(members.iter().map(|member| member.1.value).collect())
                    }
                    Op::Over => {
                        self.term.over().await;
                        Ret::Over
                    }
                    Op::Overdue => Ret::Named(ids(self.term.overdue())),
                }
            })
        }
    }
} as Real, Effort { loom_sizes: [(3, 1), (2, 2)], ..Effort::PUSH });
