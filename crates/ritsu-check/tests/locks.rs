//! `Semaphore`, `Mutex` and `RwLock` of `ritsu::sync`. All three serve in strict order.
use ritsu_check::{
    check, Call, Dropped, Generate, Held, Kept, Ledger, Line, Rng, Rule, Spec, Subject,
};

/// Counts free units. A reader takes one and a writer all of them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Permits {
    free: usize,
    // What each held guard gives back, in the order of acquisition does not matter.
    readers: usize,
    writers: usize,
    // How often the protected value was changed.
    value: usize,
}
// More units than any program has readers.
const ALL: usize = 100;

#[derive(Clone, Copy, Debug)]
enum Op {
    Acquire,
    TryAcquire,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Acquired(usize),
    Refused,
    Released,
}

fn single(op: &Op, permits: &Permits) -> Option<Line> {
    (!matches!(op, Op::Release)).then_some(Line {
        id: 0,
        units: permits.free,
        needs: 1,
        rule: Rule::Fifo,
    })
}

fn random_op(rng: &mut Rng) -> Op {
    match rng.below(10) {
        0..=3 => Op::Acquire,
        4 | 5 => Op::TryAcquire,
        _ => Op::Release,
    }
}

fn permits(free: usize) -> Permits {
    Permits {
        free,
        readers: 0,
        writers: 0,
        value: 0,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Pool(Permits);

impl Spec for Pool {
    type Op = Op;
    type Ret = Ret;
    fn step(&mut self, op: &Op) -> Option<Ret> {
        match op {
            Op::Release => {
                self.0.readers = self.0.readers.checked_sub(1)?;
                self.0.free += 1;
                Some(Ret::Released)
            }
            _ if self.0.free > 0 => {
                self.0.free -= 1;
                self.0.readers += 1;
                Some(Ret::Acquired(0))
            }
            Op::TryAcquire => Some(Ret::Refused),
            Op::Acquire => None,
        }
    }
    fn kept(&self, _: &Op) -> Kept {
        Kept::HoldsItsShare
    }
    // A permit that was already assigned passes to the next waiter.
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &Op) -> Option<Line> {
        single(op, &self.0)
    }
    fn set_aside(&self, op: &Op) -> Option<Ret> {
        matches!(op, Op::TryAcquire).then_some(Ret::Refused)
    }
}
impl Generate for Pool {
    fn initial(rng: &mut Rng) -> Self {
        Self(permits(1 + rng.below(3)))
    }
    fn op(&self, rng: &mut Rng, _: u32) -> Op {
        random_op(rng)
    }
}

check!(semaphore, Pool, lib => {
    pub struct Real {
        // Before the semaphore, so that the permits go first.
        held: Held<lib::sync::OwnedPermit>,
        pool: lib::sync::Semaphore,
    }
    impl Subject<Pool> for Real {
        fn new(initial: &Pool, _: &Ledger) -> Self {
            Self { held: Held::default(), pool: lib::sync::Semaphore::new(initial.0.free) }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                let permit = match op {
                    Op::Acquire => Some(self.pool.acquire().await),
                    Op::TryAcquire => self.pool.try_acquire(),
                    Op::Release => {
                        drop(self.held.take().await);
                        return Ret::Released;
                    }
                };
                let Some(permit) = permit else { return Ret::Refused };
                self.held.put(permit);
                Ret::Acquired(0)
            })
        }
    }
} as Real);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Exclusive(Permits);

impl Spec for Exclusive {
    type Op = Op;
    type Ret = Ret;
    fn step(&mut self, op: &Op) -> Option<Ret> {
        match op {
            Op::Release => {
                self.0.writers = self.0.writers.checked_sub(1)?;
                self.0.free = 1;
                Some(Ret::Released)
            }
            _ if self.0.free > 0 => {
                self.0.free = 0;
                self.0.writers = 1;
                self.0.value += 1;
                // The owner sees every change of its predecessors.
                Some(Ret::Acquired(self.0.value))
            }
            Op::TryAcquire => Some(Ret::Refused),
            Op::Acquire => None,
        }
    }
    fn kept(&self, _: &Op) -> Kept {
        Kept::HoldsItsShare
    }
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &Op) -> Option<Line> {
        single(op, &self.0)
    }
    fn set_aside(&self, op: &Op) -> Option<Ret> {
        matches!(op, Op::TryAcquire).then_some(Ret::Refused)
    }
}
impl Generate for Exclusive {
    fn initial(_: &mut Rng) -> Self {
        Self(permits(1))
    }
    fn op(&self, rng: &mut Rng, _: u32) -> Op {
        random_op(rng)
    }
}

check!(mutex, Exclusive, lib => {
    use lib::sync::{Mutex, OwnedMutexGuard};
    use std::sync::Arc;
    pub struct Real {
        held: Held<OwnedMutexGuard<usize>>,
        lock: Arc<Mutex<usize>>,
    }
    impl Subject<Exclusive> for Real {
        fn new(_: &Exclusive, _: &Ledger) -> Self {
            Self { held: Held::default(), lock: Arc::new(Mutex::new(0)) }
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                let guard = match op {
                    Op::Acquire => Some(self.lock.clone().lock_owned().await),
                    Op::TryAcquire => self.lock.clone().try_lock_owned(),
                    Op::Release => {
                        drop(self.held.take().await);
                        return Ret::Released;
                    }
                };
                let Some(mut guard) = guard else { return Ret::Refused };
                *guard += 1;
                let seen = *guard;
                self.held.put(guard);
                Ret::Acquired(seen)
            })
        }
    }
} as Real);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Shared(Permits);

#[derive(Clone, Copy, Debug)]
enum RwOp {
    Read,
    Write,
    TryRead,
    TryWrite,
    EndRead,
    EndWrite,
}

impl Spec for Shared {
    type Op = RwOp;
    type Ret = Ret;
    fn step(&mut self, op: &RwOp) -> Option<Ret> {
        let state = &mut self.0;
        match op {
            RwOp::EndRead => {
                state.readers = state.readers.checked_sub(1)?;
                state.free += 1;
                return Some(Ret::Released);
            }
            RwOp::EndWrite => {
                state.writers = state.writers.checked_sub(1)?;
                state.free += ALL;
                return Some(Ret::Released);
            }
            RwOp::Read | RwOp::TryRead if state.free > 0 => {
                state.free -= 1;
                state.readers += 1;
            }
            RwOp::Write | RwOp::TryWrite if state.free == ALL => {
                state.free = 0;
                state.writers = 1;
                state.value += 1;
            }
            RwOp::TryRead | RwOp::TryWrite => return Some(Ret::Refused),
            RwOp::Read | RwOp::Write => return None,
        }
        Some(Ret::Acquired(state.value))
    }
    // Readers go through one gate as well, so that one that is kept stops the others.
    fn kept(&self, op: &RwOp) -> Kept {
        match op {
            RwOp::Read | RwOp::Write => Kept::HoldsAll,
            _ => Kept::HoldsItsShare,
        }
    }
    fn dropped(&self, _: &RwOp) -> Dropped {
        Dropped::NoEffect
    }
    fn line(&self, op: &RwOp) -> Option<Line> {
        let needs = match op {
            RwOp::Read | RwOp::TryRead => 1,
            RwOp::Write | RwOp::TryWrite => ALL,
            RwOp::EndRead | RwOp::EndWrite => return None,
        };
        Some(Line {
            id: 0,
            units: self.0.free,
            needs,
            // The documentation: "or anyone is queued".
            rule: match op {
                RwOp::TryRead | RwOp::TryWrite => Rule::FifoAlone,
                _ => Rule::Fifo,
            },
        })
    }
    fn set_aside(&self, op: &RwOp) -> Option<Ret> {
        matches!(op, RwOp::TryRead | RwOp::TryWrite).then_some(Ret::Refused)
    }
}
impl Generate for Shared {
    fn initial(_: &mut Rng) -> Self {
        Self(permits(ALL))
    }
    fn op(&self, rng: &mut Rng, _: u32) -> RwOp {
        match rng.below(12) {
            0..=2 => RwOp::Read,
            3 | 4 => RwOp::Write,
            5 => RwOp::TryRead,
            6 => RwOp::TryWrite,
            7..=9 => RwOp::EndRead,
            _ => RwOp::EndWrite,
        }
    }
}

check!(rwlock, Shared, lib => {
    use lib::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};
    use std::sync::Arc;
    pub struct Real {
        readers: Held<OwnedRwLockReadGuard<usize>>,
        writers: Held<OwnedRwLockWriteGuard<usize>>,
        lock: Arc<RwLock<usize>>,
    }
    impl Real {
        fn reading(&self, guard: OwnedRwLockReadGuard<usize>) -> Ret {
            let seen = *guard;
            self.readers.put(guard);
            Ret::Acquired(seen)
        }
        fn writing(&self, mut guard: OwnedRwLockWriteGuard<usize>) -> Ret {
            *guard += 1;
            let seen = *guard;
            self.writers.put(guard);
            Ret::Acquired(seen)
        }
    }
    impl Subject<Shared> for Real {
        fn new(_: &Shared, _: &Ledger) -> Self {
            Self {
                readers: Held::default(),
                writers: Held::default(),
                lock: Arc::new(RwLock::new(0)),
            }
        }
        fn start<'a>(&'a self, op: &'a RwOp) -> Call<'a, Ret> {
            Box::pin(async move {
                let lock = self.lock.clone();
                match op {
                    RwOp::Read => self.reading(lock.read_owned().await),
                    RwOp::Write => self.writing(lock.write_owned().await),
                    RwOp::TryRead => {
                        lock.try_read_owned().map_or(Ret::Refused, |guard| self.reading(guard))
                    }
                    RwOp::TryWrite => {
                        lock.try_write_owned().map_or(Ret::Refused, |guard| self.writing(guard))
                    }
                    RwOp::EndRead => {
                        drop(self.readers.take().await);
                        Ret::Released
                    }
                    RwOp::EndWrite => {
                        drop(self.writers.take().await);
                        Ret::Released
                    }
                }
            })
        }
    }
} as Real);
