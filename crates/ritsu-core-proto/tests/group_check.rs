//! The specification of `JoinSet` with real tasks. A runtime cannot take part, because its
//! workers would run beside the calls. So clients run the queued tasks themselves.
use ritsu_check::{
    check, Call, Dropped, Effort, Generate, Held, Ledger, Payload, Rng, Spec, Subject,
};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Queued { aborted: bool },
    Ended { output: bool },
}

/// Client 0 owns the set. The others are the workers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Family {
    // In the order in which they were added.
    children: Vec<(u32, State)>,
    // Pairs of a child and one that had ended before the first was added.
    behind: Vec<(u32, u32)>,
    // In two queues, so that children end in different orders.
    queued: [Vec<u32>; 2],
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Spawn(u32),
    Next,
    Len,
    /// Through an abort handle.
    AbortOldest,
    AbortAll,
    /// Take the oldest task of a queue and run it.
    Run(usize),
    /// Take it and drop it, as a queue does that goes away.
    Forget(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Done,
    Count(usize),
    Ran(u32),
    /// The child, and whether it had an output.
    Joined(Option<(u32, bool)>),
}

fn abort(state: &mut State) {
    if let State::Queued { aborted } = state {
        *aborted = true;
    }
}

impl Family {
    fn join(&mut self, place: usize) -> Option<Ret> {
        let (id, State::Ended { output }) = self.children[place] else {
            return None;
        };
        if self.behind.iter().any(|&(late, _)| late == id) {
            return None;
        }
        self.children.remove(place);
        self.behind.retain(|&(_, early)| early != id);
        Some(Ret::Joined(Some((id, output))))
    }
    fn end(&mut self, queue: usize, place: usize, forget: bool) -> Ret {
        let id = self.queued[queue].remove(place);
        for (_, state) in self.children.iter_mut().filter(|child| child.0 == id) {
            let aborted = *state == State::Queued { aborted: true };
            *state = State::Ended {
                output: !aborted && !forget,
            };
        }
        Ret::Ran(id)
    }
}

impl Spec for Family {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Spawn(id) => {
                for (early, state) in &self.children {
                    if matches!(state, State::Ended { .. }) {
                        self.behind.push((id, *early));
                    }
                }
                self.children.push((id, State::Queued { aborted: false }));
                self.queued[id as usize % 2].push(id);
                Ret::Done
            }
            Op::Next if self.children.is_empty() => Ret::Joined(None),
            Op::Next => {
                let ended = |child: &(u32, State)| matches!(child.1, State::Ended { .. });
                let place = self.children.iter().position(ended)?;
                return self.join(place);
            }
            Op::Len => Ret::Count(self.children.len()),
            Op::AbortOldest => {
                if let Some((_, state)) = self.children.first_mut() {
                    abort(state);
                }
                Ret::Done
            }
            Op::AbortAll => {
                self.children
                    .iter_mut()
                    .for_each(|child| abort(&mut child.1));
                Ret::Done
            }
            Op::Run(queue) | Op::Forget(queue) if self.queued[queue].is_empty() => return None,
            Op::Run(queue) => self.end(queue, 0, false),
            Op::Forget(queue) => self.end(queue, 0, true),
        })
    }

    // Among the children that have ended the set decides, but one that has ended comes before
    // all that are added later. Which task a client gets is a matter of this test.
    fn resolve(&mut self, op: &Op, seen: &Ret) -> Option<Ret> {
        match (op, seen) {
            (Op::Next, Ret::Joined(Some((id, _)))) => {
                let place = self.children.iter().position(|child| child.0 == *id)?;
                self.join(place)
            }
            (Op::Run(queue) | Op::Forget(queue), Ret::Ran(id)) => {
                let place = self.queued[*queue].iter().position(|other| other == id)?;
                Some(self.end(*queue, place, matches!(op, Op::Forget(_))))
            }
            _ => self.step(op),
        }
    }

    // A dropped wait loses neither a child nor a result.
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Family {
    fn initial(_: &mut Rng) -> Self {
        Self::default()
    }
    fn op(&self, _: &mut Rng, _: u32) -> Op {
        unreachable!("every call belongs to a client")
    }
    fn op_of(&self, rng: &mut Rng, serial: u32, client: usize) -> Op {
        match (client, rng.below(20)) {
            (0, 0..=8) => Op::Spawn(serial),
            (0, 9) => Op::AbortAll,
            (0, 10..=11) => Op::AbortOldest,
            (0, 12) => Op::Len,
            (0, _) => Op::Next,
            (_, n @ 0..=2) => Op::Forget(n % 2),
            (_, n) => Op::Run(n % 2),
        }
    }
}

// One client does most of the work.
const OWNER: Effort = Effort {
    loom_sizes: [(2, 2), (2, 3)],
    size: (3, 7),
    ..Effort::PUSH
};

check!(join_set, Family, lib = [ritsu_core_proto, ritsu_core_loom, ritsu_core_shuttle] => {
    use lib::{group::{Lock, Set}, task::{self, Handle, Runnable, Schedule}};
    use ritsu::internal::children::Key;

    pub struct Nowhere;
    impl Schedule for Nowhere {
        fn schedule(_: Runnable<Self>) {
            unreachable!("a task is queued from the start to its end");
        }
    }

    // As in a queue of the scheduler, a lock orders the turn after the spawn. The one in `Held`
    // is hidden from the checkers.
    type Queued = Lock<Option<Runnable<Nowhere>>>;
    type Owned = (Set<Handle<Payload>>, Vec<(u32, Key)>);

    pub struct Real {
        set: Mutex<Option<Owned>>,
        queued: [Held<(u32, Queued)>; 2],
        ledger: Ledger,
    }

    /// Lends the set to one call and takes it back, also if that is dropped.
    struct Lent<'a>(&'a Mutex<Option<Owned>>, Option<Owned>);
    impl Drop for Lent<'_> {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = self.1.take();
        }
    }

    impl Subject<Family> for Real {
        fn new(_: &Family, ledger: &Ledger) -> Self {
            Self {
                set: Mutex::new(Some((Set::default(), Vec::new()))),
                queued: Default::default(),
                ledger: ledger.clone(),
            }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                if let Op::Run(queue) | Op::Forget(queue) = *op {
                    let (id, place) = self.queued[queue].take().await;
                    let task = place.lock().unwrap().take().expect("queued once");
                    if matches!(op, Op::Run(_)) {
                        assert!(task.run().is_none(), "it ends with its first poll");
                    }
                    return Ret::Ran(id);
                }
                let part = self.set.lock().unwrap().take();
                let mut lent = Lent(&self.set, part);
                let (set, keys) = lent.1.as_mut().expect("one client owns the set");
                match *op {
                    Op::Spawn(id) => {
                        let output = self.ledger.payload(id);
                        let (task, handle) = task::new(std::future::ready(output), Nowhere);
                        keys.push((id, set.insert(handle)));
                        let place = Lock::new(None);
                        *place.lock().unwrap() = Some(task);
                        self.queued[id as usize % 2].put((id, place));
                        Ret::Done
                    }
                    Op::Next => Ret::Joined(set.join_next().await.map(|(key, result)| {
                        assert!(set.get(key).is_none(), "a joined child is gone");
                        let place = keys.iter().position(|child| child.1 == key);
                        let (id, _) = keys.remove(place.expect("joined once"));
                        if let Ok(output) = &result {
                            assert_eq!(output.value, id);
                        }
                        (id, result.is_ok())
                    })),
                    Op::Len => Ret::Count(set.len()),
                    Op::AbortOldest => {
                        if let Some((_, key)) = keys.first() {
                            set.get(*key).expect("not joined").abort_handle().abort();
                        }
                        Ret::Done
                    }
                    Op::AbortAll => {
                        set.values().for_each(Handle::abort);
                        Ret::Done
                    }
                    Op::Run(_) | Op::Forget(_) => unreachable!("handled above"),
                }
            })
        }
    }
} as Real, OWNER);
