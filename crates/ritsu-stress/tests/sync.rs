//! Locks and signals compared with sequential models, one poll at a time.
//!
//! Each object is created before its world, because operations borrow it.

use ritsu::sync::{
    Barrier, CancellationToken, Condvar, CountdownLatch, Mutex, MutexGuard, OnceCell, Party,
    Phaser, RwLock, VersionedEvent, WaitGroup,
};
use ritsu::{
    internal::WaitQueue,
    sync::{AutoResetEvent, Event, ManualResetEvent, Notify, Semaphore},
};
use ritsu_stress::{explore, model, note, Ledger, Probe, Probes, Rng, Slot, Token, World};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    future::Future,
    ops::{Deref, DerefMut},
    pin::Pin,
    sync::Arc,
};

type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Objects that hand out a counted right to one waiter at a time.
trait Grants<'a> {
    fn wait(&self) -> Boxed<'a, Option<Box<dyn Release + 'a>>>;
    fn try_wait(&self) -> Option<Option<Box<dyn Release + 'a>>>;
    /// Create a right out of nothing, for signals.
    fn signal(&self) {}
    fn free(&self) -> Option<usize>;
}
trait Release {}
impl<T> Release for T {}

struct Permits<'a>(&'a Semaphore);
impl<'a> Grants<'a> for Permits<'a> {
    fn wait(&self) -> Boxed<'a, Option<Box<dyn Release + 'a>>> {
        let pool = self.0;
        Box::pin(async move { Some(Box::new(pool.acquire().await) as Box<dyn Release>) })
    }
    fn try_wait(&self) -> Option<Option<Box<dyn Release + 'a>>> {
        self.0
            .try_acquire()
            .map(|p| Some(Box::new(p) as Box<dyn Release>))
    }
    fn free(&self) -> Option<usize> {
        Some(self.0.available_permits())
    }
}
struct Exclusive<'a>(&'a Mutex<u64>);
impl<'a> Grants<'a> for Exclusive<'a> {
    fn wait(&self) -> Boxed<'a, Option<Box<dyn Release + 'a>>> {
        let lock = self.0;
        Box::pin(async move {
            let mut guard = lock.lock().await;
            *guard += 1;
            Some(Box::new(guard) as Box<dyn Release>)
        })
    }
    fn try_wait(&self) -> Option<Option<Box<dyn Release + 'a>>> {
        self.0
            .try_lock()
            .map(|g| Some(Box::new(g) as Box<dyn Release>))
    }
    fn free(&self) -> Option<usize> {
        None
    }
}
struct Signals<'a>(&'a Notify);
impl<'a> Grants<'a> for Signals<'a> {
    fn wait(&self) -> Boxed<'a, Option<Box<dyn Release + 'a>>> {
        let signal = self.0;
        Box::pin(async move {
            signal.notified().await;
            None
        })
    }
    fn try_wait(&self) -> Option<Option<Box<dyn Release + 'a>>> {
        None
    }
    fn signal(&self) {
        self.0.notify_one();
    }
    fn free(&self) -> Option<usize> {
        None
    }
}
struct Auto<'a>(&'a AutoResetEvent);
impl<'a> Grants<'a> for Auto<'a> {
    fn wait(&self) -> Boxed<'a, Option<Box<dyn Release + 'a>>> {
        let signal = self.0;
        Box::pin(async move {
            signal.wait().await;
            None
        })
    }
    fn try_wait(&self) -> Option<Option<Box<dyn Release + 'a>>> {
        self.0.try_wait().then_some(None)
    }
    fn signal(&self) {
        self.0.set();
    }
    fn free(&self) -> Option<usize> {
        Some(usize::from(self.0.is_set()))
    }
}

struct Fifo<'a, G> {
    object: G,
    /// Free rights are kept at one, as for signals.
    merges: bool,
    has_try: bool,
    free: usize,
    /// Waiters in the order of their first pending poll, and whether the
    /// right was already assigned to them.
    queue: Vec<(usize, bool)>,
    held: Vec<Box<dyn Release + 'a>>,
    next: usize,
}
impl<'a, G: Grants<'a>> Fifo<'a, G> {
    fn new(object: G, free: usize, merges: bool, has_try: bool) -> Self {
        Self {
            object,
            merges,
            has_try,
            free,
            queue: Vec::new(),
            held: Vec::new(),
            next: 0,
        }
    }
    fn give(&mut self) {
        match self.queue.iter_mut().find(|(_, assigned)| !assigned) {
            Some((_, assigned)) => *assigned = true,
            None if self.merges => self.free = 1,
            None => self.free += 1,
        }
    }
}
impl<'a, G: Grants<'a>> World<'a> for Fifo<'a, G> {
    type Tag = usize;
    type Out = Option<Box<dyn Release + 'a>>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'a, usize, Self::Out>) {
        match rng.below(10) {
            0..=3 => {
                self.next += 1;
                probes.start(self.next, self.object.wait());
            }
            4..=7 if self.merges => {
                note(|| "signal".into());
                self.object.signal();
                self.give();
            }
            4..=7 => {
                if !self.held.is_empty() {
                    note(|| "release".into());
                    drop(self.held.swap_remove(rng.below(self.held.len())));
                    self.give();
                }
            }
            _ if self.has_try => {
                let taken = self.object.try_wait();
                note(|| format!("try: {}", taken.is_some()));
                assert_eq!(taken.is_some(), self.free > 0, "try");
                if let Some(right) = taken {
                    self.free -= 1;
                    self.held.extend(right);
                }
            }
            _ => {}
        }
    }
    fn ready(&mut self, id: usize, out: Self::Out) {
        match self.queue.iter().position(|&(other, _)| other == id) {
            Some(index) => assert!(self.queue.remove(index).1, "{id} overtook the queue"),
            None => {
                assert!(self.free > 0, "{id} acquired a right that is not free");
                self.free -= 1;
            }
        }
        self.held.extend(out);
    }
    fn pending(&mut self, &id: &usize) {
        match self.queue.iter().find(|&&(other, _)| other == id) {
            Some((_, assigned)) => assert!(!assigned, "{id} ignored its right"),
            None => {
                assert_eq!(self.free, 0, "{id} waits although a right is free");
                self.queue.push((id, false));
            }
        }
    }
    fn cancelled(&mut self, id: usize, _: bool, _: bool) {
        if let Some(index) = self.queue.iter().position(|&(other, _)| other == id) {
            if self.queue.remove(index).1 {
                self.give();
            }
        }
    }
    fn check(&mut self, probes: &Probes<'a, usize, Self::Out>) {
        if let Some(free) = self.object.free() {
            assert_eq!(free, self.free, "free rights");
        }
        for (id, probe) in probes.iter().filter(|(_, probe)| !probe.starved()) {
            if let Some((_, assigned)) = self.queue.iter().find(|(other, _)| other == id) {
                assert_eq!(probe.woken(), *assigned, "wake of {id}");
            }
        }
    }
}

#[test]
fn semaphore_model() {
    model("semaphore_model", 120, |rng, steps| {
        let permits = rng.below(4);
        let pool = Semaphore::new(permits);
        let mut world = Fifo::new(Permits(&pool), permits, false, true);
        explore(&mut world, rng, steps);
        drop(world);
        assert_eq!(pool.available_permits(), permits, "permits were lost");
    });
}
#[test]
fn mutex_model() {
    model("mutex_model", 120, |rng, steps| {
        let lock = Mutex::new(0);
        explore(&mut Fifo::new(Exclusive(&lock), 1, false, true), rng, steps);
        assert!(lock.try_lock().is_some(), "the lock stayed closed");
        lock.into_inner();
    });
}
#[test]
fn notify_model() {
    model("notify_model", 120, |rng, steps| {
        let signal = Notify::new();
        explore(&mut Fifo::new(Signals(&signal), 0, true, false), rng, steps);
    });
}
#[test]
fn auto_reset_model() {
    model("auto_reset_model", 120, |rng, steps| {
        let raised = rng.chance(50);
        let signal = AutoResetEvent::new(raised);
        let mut world = Fifo::new(Auto(&signal), usize::from(raised), true, true);
        explore(&mut world, rng, steps);
    });
}

// Borrowed and owned guards behave alike and share one queue.
type Reader<'a> = Box<dyn Deref<Target = u64> + 'a>;
type Writer<'a> = Box<dyn DerefMut<Target = u64> + 'a>;
enum Guard<'a> {
    Read(Reader<'a>),
    Write(Writer<'a>),
}
struct Shared<'a> {
    lock: &'a Arc<RwLock<u64>>,
    value: u64,
    readers: Vec<Reader<'a>>,
    writer: Option<Writer<'a>>,
    /// Waiters in the order of their first pending poll. True for writers.
    queue: Vec<(usize, bool)>,
    next: usize,
}
impl<'a> Shared<'a> {
    fn hold(&mut self, guard: Guard<'a>) {
        assert!(self.writer.is_none(), "a guard next to a writer");
        match guard {
            Guard::Read(guard) => {
                assert_eq!(**guard, self.value);
                self.readers.push(guard);
            }
            Guard::Write(mut guard) => {
                assert!(self.readers.is_empty(), "a writer next to readers");
                assert_eq!(**guard, self.value);
                self.value += 1;
                **guard += 1;
                self.writer = Some(guard);
            }
        }
    }
}
impl<'a> World<'a> for Shared<'a> {
    type Tag = (usize, bool);
    type Out = Guard<'a>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'a, Self::Tag, Guard<'a>>) {
        let lock = self.lock;
        self.next += 1;
        let owned = rng.chance(50);
        match rng.below(10) {
            0..=2 => probes.start((self.next, false), async move {
                Guard::Read(if owned {
                    Box::new(lock.clone().read_owned().await)
                } else {
                    Box::new(lock.read().await)
                })
            }),
            3 => probes.start((self.next, true), async move {
                Guard::Write(if owned {
                    Box::new(lock.clone().write_owned().await)
                } else {
                    Box::new(lock.write().await)
                })
            }),
            4..=6 => {
                note(|| "release".into());
                if self.writer.take().is_none() && !self.readers.is_empty() {
                    drop(self.readers.swap_remove(rng.below(self.readers.len())));
                }
            }
            7 | 8 => {
                let guard: Option<Reader> = if owned {
                    lock.clone().try_read_owned().map(|g| Box::new(g) as _)
                } else {
                    lock.try_read().map(|g| Box::new(g) as _)
                };
                note(|| format!("try_read: {}", guard.is_some()));
                // Reads without a writer ahead have their share already.
                let open = self.writer.is_none() && self.queue.iter().all(|other| !other.1);
                assert_eq!(guard.is_some(), open, "try_read");
                guard.into_iter().for_each(|g| self.hold(Guard::Read(g)));
            }
            _ => {
                let guard: Option<Writer> = if owned {
                    lock.clone().try_write_owned().map(|g| Box::new(g) as _)
                } else {
                    lock.try_write().map(|g| Box::new(g) as _)
                };
                note(|| format!("try_write: {}", guard.is_some()));
                let unused = self.writer.is_none() && self.readers.is_empty();
                assert_eq!(
                    guard.is_some(),
                    unused && self.queue.is_empty(),
                    "try_write"
                );
                guard.into_iter().for_each(|g| self.hold(Guard::Write(g)));
            }
        }
    }
    fn ready(&mut self, tag: Self::Tag, guard: Guard<'a>) {
        let place = self.queue.iter().position(|&other| other == tag);
        // Reads get their shares together and can return in any order.
        let ahead = &self.queue[..place.unwrap_or(self.queue.len())];
        let together = !tag.1 && ahead.iter().all(|other| !other.1);
        assert!(
            ahead.is_empty() || together,
            "{tag:?} overtook {:?}",
            self.queue
        );
        if let Some(place) = place {
            self.queue.remove(place);
        }
        self.hold(guard);
    }
    fn pending(&mut self, tag: &Self::Tag) {
        if !self.queue.contains(tag) {
            self.queue.push(*tag);
        }
    }
    fn cancelled(&mut self, tag: Self::Tag, _: bool, _: bool) {
        self.queue.retain(|&other| other != tag);
    }
    fn idle(&mut self, _: &Probes<'a, Self::Tag, Guard<'a>>) {
        let Some(&(id, write)) = self.queue.first() else {
            return;
        };
        let blocked = self.writer.is_some() || write && !self.readers.is_empty();
        assert!(blocked, "{id} sleeps although the lock is open");
    }
}

#[test]
fn rwlock_model() {
    model("rwlock_model", 150, |rng, steps| {
        let lock = Arc::new(RwLock::new(0));
        let mut world = Shared {
            lock: &lock,
            value: 0,
            readers: Vec::new(),
            writer: None,
            queue: Vec::new(),
            next: 0,
        };
        explore(&mut world, rng, steps);
        let value = world.value;
        drop(world);
        assert!(lock.try_write().is_some(), "the lock stayed closed");
        let lock = Arc::into_inner(lock).expect("a guard kept the lock alive");
        assert_eq!(lock.into_inner(), value);
    });
}

struct Rounds<'a> {
    barrier: &'a Barrier,
    target: usize,
    waiting: BTreeSet<usize>,
    released: BTreeSet<usize>,
    next: usize,
}
impl<'a> World<'a> for Rounds<'a> {
    type Tag = usize;
    type Out = bool;
    fn step(&mut self, _: &mut Rng, probes: &mut Probes<'a, usize, bool>) {
        self.next += 1;
        let barrier = self.barrier;
        probes.start(self.next, async { barrier.wait().await.is_leader() });
    }
    fn ready(&mut self, id: usize, leader: bool) {
        if self.released.remove(&id) {
            assert!(!leader, "two leaders");
        } else {
            assert!(!self.waiting.contains(&id), "{id} left an open round");
            assert_eq!(self.waiting.len() + 1, self.target, "wrong round size");
            assert!(leader, "no leader");
            self.released.append(&mut self.waiting);
        }
    }
    fn pending(&mut self, &id: &usize) {
        assert!(!self.released.contains(&id), "{id} ignored its release");
        self.waiting.insert(id);
        assert!(
            self.waiting.len() < self.target,
            "a full round did not open"
        );
    }
    fn cancelled(&mut self, id: usize, _: bool, _: bool) {
        self.waiting.remove(&id);
        self.released.remove(&id);
    }
    fn check(&mut self, probes: &Probes<'a, usize, bool>) {
        for (id, probe) in probes
            .iter()
            .filter(|(_, probe)| probe.polled() && !probe.starved())
        {
            assert_eq!(probe.woken(), self.released.contains(id), "wake of {id}");
        }
    }
}

#[test]
fn barrier_model() {
    model("barrier_model", 120, |rng, steps| {
        let target = rng.below(5);
        let barrier = Barrier::new(target);
        let mut world = Rounds {
            barrier: &barrier,
            target: target.max(1),
            waiting: BTreeSet::new(),
            released: BTreeSet::new(),
            next: 0,
        };
        explore(&mut world, rng, steps);
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wait {
    Asleep,
    /// Selected by notify_one. The selection must not be lost.
    One,
    All,
}
struct Conditions<'a> {
    lock: &'a Mutex<u64>,
    condition: &'a Condvar,
    guard: Option<MutexGuard<'a, u64>>,
    /// In the order in which they started to wait.
    waits: Vec<(usize, Wait)>,
    next: usize,
}
impl Conditions<'_> {
    fn select(&mut self) -> bool {
        let oldest = self
            .waits
            .iter_mut()
            .find(|(_, wait)| *wait == Wait::Asleep);
        oldest.map(|(_, wait)| *wait = Wait::One).is_some()
    }
}
impl<'a> World<'a> for Conditions<'a> {
    type Tag = usize;
    type Out = MutexGuard<'a, u64>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'a, usize, Self::Out>) {
        match rng.below(10) {
            0..=3 => {
                let guard = self.guard.take().or_else(|| self.lock.try_lock());
                if let Some(guard) = guard {
                    self.next += 1;
                    let condition = self.condition;
                    probes.start(self.next, condition.wait(guard));
                }
            }
            4..=5 => {
                note(|| "notify_one".into());
                assert_eq!(self.condition.notify_one(), self.select(), "notify_one");
            }
            6 => {
                note(|| "notify_all".into());
                let asleep = self
                    .waits
                    .iter_mut()
                    .filter(|(_, wait)| *wait == Wait::Asleep);
                let count = asleep.map(|(_, wait)| *wait = Wait::All).count();
                assert_eq!(self.condition.notify_all(), count, "notify_all");
            }
            7 => {
                if self.guard.is_none() {
                    self.guard = self.lock.try_lock();
                    note(|| format!("try_lock: {}", self.guard.is_some()));
                }
            }
            _ => {
                note(|| "unlock".into());
                self.guard = None;
            }
        }
    }
    fn ready(&mut self, id: usize, guard: Self::Out) {
        assert!(self.guard.is_none(), "two owners of the mutex");
        let index = self.waits.iter().position(|&(other, _)| other == id);
        let (_, wait) = self
            .waits
            .remove(index.expect("the first poll was pending"));
        assert_ne!(wait, Wait::Asleep, "{id} woke without a notification");
        self.guard = Some(guard);
    }
    fn pending(&mut self, &id: &usize) {
        if !self.waits.iter().any(|&(other, _)| other == id) {
            self.waits.push((id, Wait::Asleep));
        }
    }
    fn cancelled(&mut self, id: usize, _: bool, _: bool) {
        if let Some(index) = self.waits.iter().position(|&(other, _)| other == id) {
            if self.waits.remove(index).1 == Wait::One {
                self.select();
            }
        }
    }
    fn idle(&mut self, probes: &Probes<'a, usize, Self::Out>) {
        if self.guard.is_none() {
            for (id, wait) in &self.waits {
                assert_eq!(*wait, Wait::Asleep, "{id} was notified but sleeps");
            }
        }
        assert_eq!(probes.len(), self.waits.len());
    }
}

#[test]
fn condvar_model() {
    model("condvar_model", 150, |rng, steps| {
        let lock = Mutex::new(0);
        let condition = Condvar::new();
        let mut world = Conditions {
            lock: &lock,
            condition: &condition,
            guard: None,
            waits: Vec::new(),
            next: 0,
        };
        explore(&mut world, rng, steps);
        drop(world);
        assert!(lock.try_lock().is_some(), "the mutex stayed closed");
    });
}

/// A waiter selected by notify_one passes its notification on when it is
/// dropped, even if notify_all ran after the selection.
#[test]
fn condvar_forwards_after_notify_all() {
    let lock = Mutex::new(());
    let condition = Condvar::new();
    let mut first = Probe::new(condition.wait(lock.try_lock().unwrap()));
    assert!(first.poll(false).is_pending());
    assert!(condition.notify_one());
    assert_eq!(condition.notify_all(), 0);
    let mut second = Probe::new(condition.wait(lock.try_lock().unwrap()));
    assert!(second.poll(false).is_pending());
    drop(first);
    assert!(second.woken(), "the notification disappeared");
}

struct Member {
    party: Slot<Party>,
    /// The phase in which it arrived, until it observes the next one.
    arrived: Option<u64>,
}
struct Phases {
    phaser: Phaser,
    phase: u64,
    members: BTreeMap<usize, Member>,
    next: usize,
}
impl Phases {
    fn advance(&mut self) {
        let phase = self.phase;
        // The departure of the last party also ends the phase, once.
        if self.members.values().all(|m| m.arrived == Some(phase)) {
            self.phase += 1;
        }
    }
}
impl World<'static> for Phases {
    type Tag = usize;
    type Out = Option<u64>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, usize, Option<u64>>) {
        let ids: Vec<usize> = self.members.keys().copied().collect();
        let pick = (!ids.is_empty()).then(|| ids[rng.below(ids.len())]);
        match rng.below(10) {
            0..=1 => {
                if ids.len() < 5 {
                    note(|| format!("register {}", self.next));
                    let party = Slot::new(self.phaser.register().expect("room"));
                    self.members.insert(
                        self.next,
                        Member {
                            party,
                            arrived: None,
                        },
                    );
                    self.next += 1;
                }
            }
            2 => {
                let Some(id) = pick else { return };
                if let Some(party) = self.members[&id].party.take() {
                    note(|| format!("deregister {id}"));
                    self.members.remove(&id);
                    if rng.chance(50) {
                        party.deregister();
                    } else {
                        drop(party);
                    }
                    self.advance();
                }
            }
            _ => {
                let Some(id) = pick else { return };
                let Some(mut party) = self.members[&id].party.lend() else {
                    return;
                };
                probes.start(id, async move { party.arrive_and_wait().await });
            }
        }
    }
    fn ready(&mut self, id: usize, phase: Option<u64>) {
        // The last arrival completes in its first poll.
        if self.members[&id].arrived.is_none() {
            self.members.get_mut(&id).unwrap().arrived = Some(self.phase);
            self.advance();
        }
        let arrived = self.members.get_mut(&id).unwrap().arrived.take().unwrap();
        assert!(arrived < self.phase, "{id} left before the phase ended");
        assert_eq!(phase, Some(arrived + 1));
    }
    fn pending(&mut self, id: &usize) {
        let phase = self.phase;
        let arrived = *self
            .members
            .get_mut(id)
            .unwrap()
            .arrived
            .get_or_insert(phase);
        assert_eq!(arrived, phase, "{id} ignored the end of its phase");
        self.advance();
        assert_eq!(phase, self.phase, "a complete phase did not end");
    }
    fn check(&mut self, _: &Probes<'static, usize, Option<u64>>) {
        assert_eq!(self.phaser.phase(), self.phase);
        assert_eq!(self.phaser.registered(), self.members.len());
    }
}

#[test]
fn phaser_model() {
    model("phaser_model", 150, |rng, steps| {
        let mut world = Phases {
            phaser: Phaser::new(),
            phase: 0,
            members: BTreeMap::new(),
            next: 0,
        };
        explore(&mut world, rng, steps);
    });
}

/// Waits whose outcome is known from one flag per operation.
struct Broadcasts {
    token: CancellationToken,
    raised: bool,
    event: Event,
    line: WaitQueue,
    gate: ManualResetEvent,
    open: bool,
    latch: CountdownLatch,
    count: usize,
    group: WaitGroup,
    workers: Vec<ritsu::sync::WaitGuard>,
    /// Pending waits, by kind, and whether each was released.
    waits: BTreeMap<usize, (Kind, bool)>,
    next: usize,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Token,
    Event,
    Line,
    Gate,
    Latch,
    Group,
}
impl Broadcasts {
    fn release(&mut self, kind: Kind) -> usize {
        let waits = self.waits.values_mut();
        let asleep = waits.filter(|(other, released)| *other == kind && !released);
        asleep.map(|(_, released)| *released = true).count()
    }
}
impl World<'static> for Broadcasts {
    type Tag = (usize, Kind);
    type Out = ();
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, Self::Tag, ()>) {
        self.next += 1;
        let id = self.next;
        match rng.below(20) {
            0 | 1 => {
                let token = self.token.clone();
                probes.start((id, Kind::Token), async move { token.cancelled().await });
            }
            2 | 3 => {
                self.waits.insert(id, (Kind::Event, false));
                probes.start((id, Kind::Event), self.event.listen());
            }
            4 | 5 => {
                self.waits.insert(id, (Kind::Line, false));
                probes.start((id, Kind::Line), self.line.register());
            }
            6 | 7 => {
                self.waits.insert(id, (Kind::Gate, self.open));
                probes.start((id, Kind::Gate), self.gate.wait());
            }
            8 => {
                let latch = self.latch.clone();
                probes.start((id, Kind::Latch), async move { latch.wait().await });
            }
            9 => {
                let group = self.group.clone();
                probes.start((id, Kind::Group), async move { group.wait().await });
            }
            10 if rng.chance(20) => {
                note(|| "cancel token".into());
                assert_eq!(self.token.cancel(), !self.raised);
                self.raised = true;
                self.release(Kind::Token);
            }
            11 => {
                note(|| "notify event".into());
                let count = self.event.notify_all();
                assert_eq!(count, self.release(Kind::Event), "notify_all");
            }
            12 | 13 => {
                note(|| "wake_one".into());
                let mut waits = self.waits.values_mut();
                let oldest = waits.find(|(kind, released)| *kind == Kind::Line && !released);
                let found = oldest.map(|(_, released)| *released = true).is_some();
                assert_eq!(self.line.wake_one(), found, "wake_one");
            }
            14 if rng.chance(30) => {
                note(|| "wake_all".into());
                assert_eq!(self.line.wake_all(), self.release(Kind::Line), "wake_all");
            }
            15 => {
                note(|| "set gate".into());
                assert_eq!(self.gate.set(), !self.open);
                self.open = true;
                self.release(Kind::Gate);
            }
            16 => {
                note(|| "reset gate".into());
                assert_eq!(self.gate.reset(), self.open);
                self.open = false;
            }
            17 => {
                note(|| "count down".into());
                let last = self.count == 1;
                assert_eq!(self.latch.count_down(), last);
                self.count = self.count.saturating_sub(1);
                if last {
                    self.release(Kind::Latch);
                }
            }
            18 => {
                note(|| "add worker".into());
                self.workers.push(self.group.worker());
            }
            19 if !self.workers.is_empty() => {
                note(|| "finish worker".into());
                let worker = self.workers.swap_remove(rng.below(self.workers.len()));
                if rng.chance(50) {
                    worker.done();
                } else {
                    drop(worker);
                }
                if self.workers.is_empty() {
                    self.release(Kind::Group);
                }
            }
            _ => {}
        }
    }
    fn ready(&mut self, (id, kind): Self::Tag, (): ()) {
        let released = self.waits.remove(&id).is_some_and(|(_, released)| released);
        let open = match kind {
            Kind::Token => self.raised,
            Kind::Latch => self.count == 0,
            Kind::Group => self.workers.is_empty(),
            Kind::Event | Kind::Line | Kind::Gate => false,
        };
        assert!(released || open, "{kind:?} {id} completed without a reason");
    }
    fn pending(&mut self, &(id, kind): &Self::Tag) {
        let (_, released) = *self.waits.entry(id).or_insert((kind, false));
        assert!(!released, "{kind:?} {id} ignored its release");
        let open = match kind {
            Kind::Token => self.raised,
            Kind::Latch => self.count == 0,
            Kind::Group => self.workers.is_empty(),
            Kind::Event | Kind::Line | Kind::Gate => false,
        };
        assert!(!open, "{kind:?} {id} sleeps although it is open");
    }
    fn cancelled(&mut self, (id, _): Self::Tag, _: bool, _: bool) {
        self.waits.remove(&id);
    }
    fn check(&mut self, probes: &Probes<'static, Self::Tag, ()>) {
        for ((id, kind), probe) in probes
            .iter()
            .filter(|(_, probe)| probe.polled() && !probe.starved())
        {
            assert_eq!(probe.woken(), self.waits[id].1, "wake of {kind:?} {id}");
        }
        assert_eq!(self.token.is_cancelled(), self.raised);
        assert_eq!(self.gate.is_set(), self.open);
        assert_eq!(self.latch.remaining(), self.count);
        assert_eq!(self.group.remaining(), self.workers.len());
        let line = self
            .waits
            .values()
            .filter(|&&wait| wait == (Kind::Line, false));
        assert_eq!(self.line.len(), line.count());
    }
}

#[test]
fn broadcast_signals_model() {
    model("broadcast_signals_model", 150, |rng, steps| {
        let count = rng.below(6);
        let open = rng.chance(50);
        let mut world = Broadcasts {
            token: CancellationToken::new(),
            raised: false,
            event: Event::new(),
            line: WaitQueue::new(),
            gate: ManualResetEvent::new(open),
            open,
            latch: CountdownLatch::new(count),
            count,
            group: WaitGroup::new(),
            workers: Vec::new(),
            waits: BTreeMap::new(),
            next: 0,
        };
        explore(&mut world, rng, steps);
    });
}

struct Revisions {
    event: Option<VersionedEvent>,
    revision: u64,
    closed: bool,
    listeners: Vec<(Slot<ritsu::sync::VersionListener>, Slot<u64>)>,
}
impl World<'static> for Revisions {
    type Tag = usize;
    type Out = (Slot<u64>, Option<u64>);
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, usize, Self::Out>) {
        let index = rng.below(self.listeners.len().max(1));
        match rng.below(20) {
            0..=8 => {
                let Some((listener, seen)) = self.listeners.get(index).cloned() else {
                    return;
                };
                let Some(mut listener) = listener.lend() else {
                    return;
                };
                probes.start(index, async move { (seen, listener.changed().await) });
            }
            9..=14 => {
                let Some(event) = &self.event else { return };
                note(|| "notify".into());
                let expected = (!self.closed).then_some(self.revision + 1);
                assert_eq!(event.notify(), expected);
                self.revision = expected.unwrap_or(self.revision);
            }
            15 | 16 => {
                let Some(event) = &self.event else { return };
                if self.listeners.len() < 5 {
                    let seen = Slot::new(self.revision);
                    self.listeners.push((Slot::new(event.subscribe()), seen));
                }
            }
            17 | 18 => {
                if self
                    .listeners
                    .get(index)
                    .and_then(|(l, _)| l.take())
                    .is_some()
                {
                    self.listeners.remove(index);
                }
            }
            _ if rng.chance(30) => {
                note(|| "close".into());
                let Some(event) = self.event.take() else {
                    return;
                };
                if rng.chance(50) {
                    assert!(event.close());
                    assert!(!event.close());
                }
                self.closed = true;
            }
            _ => {}
        }
    }
    fn ready(&mut self, _: usize, (seen, revision): Self::Out) {
        let before = seen.with(|seen| *seen).unwrap();
        if before < self.revision {
            assert_eq!(revision, Some(self.revision));
            seen.with(|seen| *seen = self.revision);
        } else {
            assert!(
                self.closed && revision.is_none(),
                "changed without a change"
            );
        }
    }
}

#[test]
fn versioned_event_model() {
    model("versioned_event_model", 120, |rng, steps| {
        let mut world = Revisions {
            event: Some(VersionedEvent::new()),
            revision: 0,
            closed: false,
            listeners: Vec::new(),
        };
        explore(&mut world, rng, steps);
    });
}

/// Initializers wait for a decision, so that others queue behind them.
struct Once<'a> {
    cell: &'a OnceCell<Token>,
    ledger: Ledger,
    running: &'a Cell<usize>,
    gate: &'a Notify,
    fail: &'a Cell<bool>,
}
impl<'a> World<'a> for Once<'a> {
    type Tag = &'static str;
    type Out = Result<usize, ()>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'a, &'static str, Self::Out>) {
        let (cell, running, gate, fail) = (self.cell, self.running, self.gate, self.fail);
        let ledger = self.ledger.clone();
        match rng.below(10) {
            0..=3 => probes.start("init", async move {
                let init = || async {
                    struct Running<'a>(&'a Cell<usize>);
                    impl Drop for Running<'_> {
                        fn drop(&mut self) {
                            self.0.set(self.0.get() - 1);
                        }
                    }
                    assert_eq!(running.replace(running.get() + 1), 0, "two initializers");
                    let _running = Running(running);
                    let value = ledger.token();
                    gate.notified().await;
                    if fail.replace(false) {
                        Err(())
                    } else {
                        Ok(value)
                    }
                };
                cell.get_or_try_init(init).await.map(|value| value.id)
            }),
            4 => probes.start("wait", async move { Ok(cell.wait().await.id) }),
            5 if rng.chance(20) => {
                let value = ledger.token();
                probes.start("set", async move {
                    cell.set(value).await.map(|()| 0).map_err(drop)
                });
            }
            6..=7 => {
                if running.get() > 0 {
                    let failing = rng.chance(60);
                    note(|| format!("finish the initializer, failing {failing}"));
                    fail.set(failing);
                    gate.notify_one();
                }
            }
            _ => {
                if let Some(value) = cell.get() {
                    assert!(!ledger.dropped(value.id));
                }
            }
        }
    }
    fn ready(&mut self, tag: &'static str, out: Self::Out) {
        match (tag, out) {
            ("init" | "wait", Ok(id)) => assert_eq!(self.cell.get().map(|v| v.id), Some(id)),
            ("init", Err(())) => {}
            ("set", _) => assert!(self.cell.get().is_some()),
            pair => panic!("mismatched {pair:?}"),
        }
    }
    fn idle(&mut self, probes: &Probes<'a, &'static str, Self::Out>) {
        if self.cell.get().is_some() {
            assert!(probes.is_empty(), "a caller sleeps on an initialized cell");
        } else {
            let callers = probes.iter().filter(|(tag, _)| **tag != "wait").count();
            assert_eq!(self.running.get(), callers.min(1), "nobody initializes");
        }
    }
}

#[test]
fn once_cell_model() {
    model("once_cell_model", 120, |rng, steps| {
        let cell = OnceCell::new();
        let (running, fail) = (Cell::new(0), Cell::new(false));
        let gate = Notify::new();
        let ledger = Ledger::new();
        let mut world = Once {
            cell: &cell,
            ledger: ledger.clone(),
            running: &running,
            gate: &gate,
            fail: &fail,
        };
        explore(&mut world, rng, steps);
        drop(world);
        drop(cell);
        ledger.verify();
    });
}
