//! `FutureSet`, `OrderedSet` and `shared` of `ritsu::future`.
use ritsu_check::{
    check, Call, Dropped, Effort, Generate, Held, Ledger, Payload, Rng, Spec, Subject,
};
use std::{collections::VecDeque, sync::Mutex};

/// Client 0 owns the set. The others complete its children.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Children<const ORDERED: bool> {
    limit: usize,
    // In the order of their insertion, and whether each is complete.
    present: Vec<(u32, bool)>,
    // Pairs of a child and one that was complete before the first was added.
    behind: Vec<(u32, u32)>,
    // Children that somebody can still complete, in two groups, so that they complete
    // in different orders. One that left the set stays here.
    open: [Vec<u32>; 2],
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Push(u32),
    Next,
    /// Take out the oldest child. For the set without an order.
    Remove,
    Len,
    Complete(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Pushed,
    Full,
    Output(Option<u32>),
    Removed(Option<u32>),
    Count(usize),
    Completed(u32),
}

impl<const ORDERED: bool> Children<ORDERED> {
    /// Takes a child out of the set.
    fn leave(&mut self, place: usize) -> u32 {
        let id = self.present.remove(place).0;
        self.behind
            .retain(|&(late, early)| late != id && early != id);
        id
    }
    fn deliver(&mut self, place: usize) -> Ret {
        Ret::Output(Some(self.leave(place)))
    }
    fn complete(&mut self, group: usize, place: usize) -> Ret {
        let id = self.open[group].remove(place);
        for (_, done) in self.present.iter_mut().filter(|child| child.0 == id) {
            *done = true;
        }
        Ret::Completed(id)
    }
}

impl<const ORDERED: bool> Spec for Children<ORDERED> {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Push(_) if self.present.len() == self.limit => Ret::Full,
            Op::Push(id) => {
                let complete = self.present.iter().filter(|child| child.1);
                self.behind.extend(complete.map(|child| (id, child.0)));
                self.present.push((id, false));
                self.open[id as usize % 2].push(id);
                Ret::Pushed
            }
            Op::Next if self.present.is_empty() => Ret::Output(None),
            Op::Next => {
                let place = self.present.iter().position(|child| child.1)?;
                if ORDERED && place > 0 {
                    return None;
                }
                self.deliver(place)
            }
            Op::Remove if self.present.is_empty() => Ret::Removed(None),
            Op::Remove => Ret::Removed(Some(self.leave(0))),
            Op::Len => Ret::Count(self.present.len()),
            Op::Complete(group) if self.open[group].is_empty() => return None,
            Op::Complete(group) => self.complete(group, 0),
        })
    }

    // "As they complete": among children that are complete, the set decides. But one that
    // is complete comes before all that are added later, so it cannot wait forever.
    // Which child a call of this test completes is its own choice.
    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        match (op, seen) {
            (Op::Next, Ret::Output(Some(id))) if !ORDERED => {
                let place = self.present.iter().position(|child| *child == (*id, true));
                if let Some(place) = place {
                    if self.behind.iter().any(|&(late, _)| late == *id) {
                        return None;
                    }
                    return Some(self.deliver(place));
                }
            }
            (Op::Complete(group), Ret::Completed(id)) => {
                let place = self.open[*group].iter().position(|open| open == id);
                if let Some(place) = place {
                    return Some(self.complete(*group, place));
                }
            }
            _ => {}
        }
        self.step(op)
    }

    // A dropped wait loses no output.
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl<const ORDERED: bool> Generate for Children<ORDERED> {
    fn initial(rng: &mut Rng) -> Self {
        Self {
            limit: if ORDERED {
                1 + rng.below(4)
            } else {
                usize::MAX
            },
            present: Vec::new(),
            behind: Vec::new(),
            open: Default::default(),
        }
    }
    fn op(&self, _: &mut Rng, _: u32) -> Op {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
        match (client, rng.below(20)) {
            (0, 0..=8) => Op::Push(serial),
            (0, 9) if !ORDERED => Op::Remove,
            (0, 10) => Op::Len,
            (0, _) => Op::Next,
            (_, n) => Op::Complete(n % 2),
        }
    }
}

// One client does most of the work.
const OWNER: Effort = Effort {
    loom_sizes: [(2, 2), (2, 3)],
    size: (3, 7),
    ..Effort::PUSH
};

macro_rules! real {
    ($name:ident, $ordered:literal, $set:ident, $create:expr, $push:expr, $next:expr, $remove:expr) => {
        check!($name, Children<$ordered>, lib => {
            use lib::{future::$set, channel::oneshot::{channel, Receiver, Sender}};

            // The set with the keys of its children.
            type Owned = ($set<Receiver<Payload>>, VecDeque<(u32, Option<lib::future::Key>)>);

            pub struct Real {
                set: Mutex<Option<Owned>>,
                open: [Held<(u32, Sender<Payload>)>; 2],
                ledger: Ledger,
            }
            impl Subject<Children<$ordered>> for Real {
                fn new(initial: &Children<$ordered>, ledger: &Ledger) -> Self {
                    #[allow(clippy::redundant_closure_call)]
                    let set = $create(initial.limit);
                    Self {
                        set: Mutex::new(Some((set, VecDeque::new()))),
                        open: Default::default(),
                        ledger: ledger.clone(),
                    }
                }
                #[allow(clippy::redundant_closure_call)]
                fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
                    Box::pin(async move {
                        if let Op::Complete(group) = *op {
                            let (id, sender) = self.open[group].take().await;
                            // A child that was taken out returns the value.
                            drop(sender.send(self.ledger.payload(id)));
                            return Ret::Completed(id);
                        }
                        let mut lent = Lent::new(&self.set);
                        let (set, keys) = lent.1.as_mut().expect("one client owns the set");
                        match *op {
                            Op::Push(id) => {
                                let (sender, receiver) = channel();
                                let Ok(key) = $push(set, receiver) else { return Ret::Full };
                                keys.push_back((id, key));
                                self.open[id as usize % 2].put((id, sender));
                                Ret::Pushed
                            }
                            Op::Next => {
                                let output: Option<Result<Payload, _>> = $next(set).await;
                                let output = output.map(|value| value.expect("nobody drops it").value);
                                keys.retain(|child| Some(child.0) != output);
                                Ret::Output(output)
                            }
                            Op::Remove => Ret::Removed(keys.pop_front().map(|(id, key)| {
                                assert!($remove(set, key), "an undelivered child is there");
                                id
                            })),
                            Op::Len => Ret::Count(set.len()),
                            Op::Complete(_) => unreachable!("handled above"),
                        }
                    })
                }
            }
        } as Real, OWNER);
    };
}
real!(
    set,
    false,
    FutureSet,
    |_| FutureSet::new(),
    |set: &mut FutureSet<_>, child| Ok::<_, ()>(Some(set.push(child))),
    async |set: &mut FutureSet<_>| set.next().await,
    |set: &mut FutureSet<_>, key: Option<_>| set.remove(key.unwrap()).is_some()
);
real!(
    ordered,
    true,
    OrderedSet,
    |limit: usize| OrderedSet::new(limit.try_into().unwrap()),
    |set: &mut OrderedSet<_>, child| set.try_push(child).map(|()| None),
    async |set: &mut OrderedSet<_>| set.next().await,
    |_: &mut OrderedSet<_>, _: Option<_>| -> bool { unreachable!("no key to remove by") }
);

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

/// A future that needs two events, so that a clone has to drive it in between.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TwoSteps {
    events: usize,
    // Somebody has polled it to the end.
    finished: bool,
}

#[derive(Clone, Copy, Debug)]
enum SharedOp {
    /// Through a clone of its own, which goes away with the call.
    Wait,
    Peek,
    Event,
}

impl Spec for TwoSteps {
    type Op = SharedOp;
    // Whether the output was there.
    type Ret = bool;
    fn step(&mut self, op: &SharedOp) -> Option<bool> {
        match op {
            SharedOp::Wait if self.events < 2 => None,
            SharedOp::Wait => {
                self.finished = true;
                Some(true)
            }
            SharedOp::Peek => Some(self.finished),
            SharedOp::Event => {
                self.events += 1;
                Some(true)
            }
        }
    }
    // A waiting clone can finish the future without returning yet. The output is there
    // then. That a peek never polls the future itself is tested in tests/future_set.rs.
    fn resolve(&mut self, op: &SharedOp, seen: &bool) -> Option<bool> {
        if matches!(op, SharedOp::Peek) && *seen && self.events >= 2 {
            self.finished = true;
        }
        self.step(op)
    }
    fn dropped(&self, _: &SharedOp) -> Dropped {
        Dropped::NoEffect
    }
}
impl Generate for TwoSteps {
    fn initial(_: &mut Rng) -> Self {
        Self {
            events: 0,
            finished: false,
        }
    }
    fn op(&self, rng: &mut Rng, _: u32) -> SharedOp {
        match rng.below(10) {
            0..=5 => SharedOp::Wait,
            6 => SharedOp::Peek,
            _ => SharedOp::Event,
        }
    }
}

check!(shared, TwoSteps, lib => {
    use lib::{future::{shared, Shared}, channel::oneshot::{channel, Sender}};
    use std::{future::Future, pin::Pin};

    pub struct Real {
        // Never polled, so it is never responsible for the others.
        first: Shared<Pin<Box<dyn Future<Output = Payload> + Send>>>,
        events: Mutex<Vec<Sender<()>>>,
    }
    impl Subject<TwoSteps> for Real {
        fn new(_: &TwoSteps, ledger: &Ledger) -> Self {
            let (one, wait_one) = channel();
            let (two, wait_two) = channel();
            let output = ledger.payload(0);
            Self {
                first: shared(Box::pin(async move {
                    // Dropped with the object if a run ends early.
                    let _ = wait_one.await;
                    let _ = wait_two.await;
                    output
                })),
                events: Mutex::new(vec![two, one]),
            }
        }
        fn start<'a>(&'a self, op: &'a SharedOp) -> Call<'a, bool> {
            Box::pin(async move {
                match op {
                    SharedOp::Wait => {
                        self.first.clone().await;
                        true
                    }
                    SharedOp::Peek => self.first.peek().is_some(),
                    SharedOp::Event => {
                        let sender = self.events.lock().unwrap().pop();
                        sender.is_none_or(|sender| sender.send(()).is_ok())
                    }
                }
            })
        }
    }
} as Real);
