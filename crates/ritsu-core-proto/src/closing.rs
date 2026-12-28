//! The end of a runtime, as that of a scope around all its tasks.
//!
//! Each worker has a [`Roll`] under the lock of its queue. It lists the tasks that were spawned
//! there and have not ended, wherever they are now.
//!
//! | Step | Rule |
//! | --- | --- |
//! | Refuse | All workers refuse, one after another. This comes before anything is cancelled, or the place of a cancelled task would go to a new one |
//! | Wait | Until each roll was seen done. No task of a user is listed there after that, so nobody has to hold all locks at once |
//! | End | Each worker cancels what its own roll still lists, in portions |
//!
//! - **An accepted task is waited for,** because the roll refuses it or lists it, under one lock.
//! - **No ring is lost.** Whoever waits looks at the rolls under the lock of the [`Bell`]. A change
//!   that can make a roll done returns a [`Toll`], and that has to be rung after the change.
//! - **The lock of the bell comes before that of a roll.** So nobody rings with the latter in hand.
//! - Any number of threads can end the runtime at once. Each does all steps itself.
//! - While the workers begin to refuse, one can refuse a spawn and another still accept the next.
//! - Work of the runtime itself, a [`Kind::Sweep`], is accepted until the worker ends, also at a roll
//!   that was done. The wait can miss it, but then no task of a user is left either.
//! - The refusal counts the list of each worker once, under its lock.
use crate::{
    slab::Slab,
    sys::{
        self,
        sync::{
            atomic::{
                AtomicU8,
                Ordering::{Relaxed, SeqCst},
            },
            Condvar, Mutex,
        },
    },
    task::{call, discard, Later},
};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::{pin, Pin},
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    time::Instant,
};

/// How far the end of a runtime is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Tasks are accepted.
    Open,
    /// No task is accepted, and those that are there go on.
    Refusing,
    /// What is left is cancelled.
    Ending,
}

/// The [`Stage`] for everybody. It never goes back.
pub struct Phase(AtomicU8);

impl Default for Phase {
    fn default() -> Self {
        Self(AtomicU8::new(Stage::Open as u8))
    }
}

impl Phase {
    /// Go to this stage, or stay if a later one was reached.
    pub fn raise(&self, to: Stage) {
        self.0.fetch_max(to as u8, SeqCst);
    }

    /// The present stage.
    pub fn now(&self) -> Stage {
        match self.0.load(SeqCst) {
            0 => Stage::Open,
            1 => Stage::Refusing,
            _ => Stage::Ending,
        }
    }

    /// Whether this thread has not seen the end begin. It can be late. For the loop of a worker.
    #[inline(always)]
    pub fn seems_open(&self) -> bool {
        self.0.load(Relaxed) == Stage::Open as u8
    }
}

/// What asks to be listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A task of a user.
    Task,
    /// Work of the runtime itself, which has to be done while tasks are left.
    Sweep,
}

/// Somebody may wait for what has just changed. Release the lock and pay it with [`Bell::ring`].
#[must_use = "a waiting shutdown would not hear of it"]
#[derive(Debug, PartialEq, Eq)]
pub struct Toll(bool);

/// The tasks of one worker. Plain data, for use under a lock.
pub struct Roll<T> {
    live: Slab<T>,
    /// How many are in there. Counted only from the refusal on, so that a spawn costs nothing.
    left: usize,
    refusing: bool,
    ending: bool,
    /// The worker refuses pinned tasks and has none. Nobody else can see those.
    pinned_gone: bool,
}

impl<T> Default for Roll<T> {
    fn default() -> Self {
        Self {
            live: Slab::default(),
            left: 0,
            refusing: false,
            ending: false,
            pinned_gone: false,
        }
    }
}

impl<T: Clone> Roll<T> {
    /// List it and return its place, or give it back.
    #[inline]
    pub fn admit(&mut self, member: T, kind: Kind) -> Result<u32, T> {
        if self.refusing {
            if self.ending || kind == Kind::Task {
                return Err(member);
            }
            self.left += 1;
        }
        Ok(self.live.insert(member))
    }

    /// Take it off the list. Drop it after the lock.
    #[inline]
    pub fn leave(&mut self, place: u32) -> (Option<T>, Toll) {
        let member = self.live.remove(place);
        if self.refusing && member.is_some() {
            self.left -= 1;
            return (member, self.toll());
        }
        (member, Toll(false))
    }

    /// Accept no task any more.
    pub fn refuse(&mut self) -> Toll {
        if !self.refusing {
            self.refusing = true;
            self.left = self.count();
        }
        self.toll()
    }

    /// Accept nothing at all any more. From here on the list only gets shorter.
    pub fn end(&mut self) -> Toll {
        let toll = self.refuse();
        self.ending = true;
        toll
    }

    /// The worker refuses pinned tasks and has none.
    pub fn tell_pinned_gone(&mut self) -> Toll {
        self.pinned_gone = true;
        self.toll()
    }

    fn count(&self) -> usize {
        let (mut count, mut place) = (0, 0);
        while place < self.live.places() {
            if self.live.get(place).is_some() {
                count += 1;
            }
            place += 1;
        }
        count
    }

    /// Nothing is left, and no task of a user comes any more.
    pub fn is_done(&self) -> bool {
        self.refusing && self.pinned_gone && self.left == 0
    }

    fn toll(&self) -> Toll {
        Toll(self.is_done())
    }

    /// All that are listed.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.live.iter()
    }

    /// The next ones to cancel, in the order of their places, behind `last`. After [`Self::end`]
    /// this reaches all.
    pub fn portion(&self, last: Option<u32>, most: usize) -> Vec<(u32, T)> {
        let mut found = Vec::new();
        let mut place = last.map_or(0, |last| last + 1);
        while found.len() < most && place < self.live.places() {
            if let Some(member) = self.live.get(place) {
                found.push((place, member.clone()));
            }
            place += 1;
        }
        found
    }
}

/// The rolls of a runtime, each behind its own lock.
pub trait Rolls {
    /// What they list.
    type Member: Clone;
    /// How many there are.
    fn count(&self) -> usize;
    /// Use one under its lock.
    fn with<R>(&self, at: usize, use_it: impl FnOnce(&mut Roll<Self::Member>) -> R) -> R;
}

/// Rolls with locks of their own, to check the rules without workers.
pub struct Alone<T>(Box<[Mutex<Roll<T>>]>);

impl<T> Alone<T> {
    /// This many, all open.
    pub fn new(count: usize) -> Self {
        Self((0..count).map(|_| Mutex::new(Roll::default())).collect())
    }
}

impl<T: Clone> Rolls for Alone<T> {
    type Member = T;
    fn count(&self) -> usize {
        self.0.len()
    }
    fn with<R>(&self, at: usize, use_it: impl FnOnce(&mut Roll<T>) -> R) -> R {
        use_it(&mut self.0[at].lock().unwrap())
    }
}

/// Accept no task any more. After this call no worker does.
pub fn refuse(rolls: &impl Rolls, bell: &Bell) {
    for at in 0..rolls.count() {
        let toll = rolls.with(at, Roll::refuse);
        // Somebody else may wait already and have seen it before.
        bell.ring(toll);
    }
}

#[derive(Default)]
struct Waiting {
    next: u64,
    wakers: BTreeMap<u64, Waker>,
}

/// Tells that a roll is done.
#[derive(Default)]
pub struct Bell(Mutex<Waiting>);

impl Bell {
    /// Pay a toll. This calls wakers, so not under any lock.
    #[inline]
    pub fn ring(&self, toll: Toll) {
        if toll.0 {
            self.wake();
        }
    }

    #[cold]
    fn wake(&self) {
        let wakers = std::mem::take(&mut self.0.lock().unwrap().wakers);
        wakers.into_values().for_each(call);
    }
}

/// Wait until every roll is done. Call [`refuse`] first.
pub fn done<'a, D: Rolls>(rolls: &'a D, bell: &'a Bell) -> Done<'a, D> {
    Done {
        rolls,
        bell,
        passed: 0,
        number: None,
    }
}

/// See [`done`].
#[must_use = "it waits only when it is polled"]
pub struct Done<'a, D> {
    rolls: &'a D,
    bell: &'a Bell,
    /// The rolls before this one were done.
    passed: usize,
    number: Option<u64>,
}

impl<D: Rolls> Future for Done<'_, D> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let this = &mut *self;
        // Code of a user, so before the lock. The old one is dropped after it.
        let waker = context.waker().clone();
        let mut waiting = this.bell.0.lock().unwrap();
        while this.passed < this.rolls.count() {
            if this.rolls.with(this.passed, |roll| roll.is_done()) {
                this.passed += 1;
                continue;
            }
            // A ring for a later change needs this lock.
            let number = *this.number.get_or_insert_with(|| {
                waiting.next += 1;
                waiting.next
            });
            let old = waiting.wakers.insert(number, waker);
            drop(waiting);
            discard(old);
            return Poll::Pending;
        }
        Poll::Ready(())
    }
}

impl<D> Drop for Done<'_, D> {
    fn drop(&mut self) {
        if let Some(number) = self.number {
            let old = self.bell.0.lock().unwrap().wakers.remove(&number);
            discard(old);
        }
    }
}

#[derive(Default)]
struct Leaving {
    workers: Vec<usize>,
    /// Threads that call wakers.
    calling: usize,
}

/// Which workers have ended, and who is still called at the end.
///
/// Whoever waited for something of the runtime has to hear of its end. Their wakers can block, so
/// neither a worker nor a caller with a limit calls them. A thread does that, which is started only
/// if there are any. It also comes if all workers are stuck.
#[derive(Default)]
pub struct Exits {
    leaving: Mutex<Leaving>,
    changed: Condvar,
}

impl Exits {
    /// Let another thread call these. If none can be started, this one does.
    pub fn announce(self: &Arc<Self>, later: Later) {
        if later.is_empty() {
            return;
        }
        // In a place of its own, because a thread that cannot be started drops what it was given.
        let later = Arc::new(std::sync::Mutex::new(later));
        self.leaving.lock().unwrap().calling += 1;
        let run = {
            let (exits, later) = (self.clone(), later.clone());
            move || {
                std::mem::take(&mut *later.lock().unwrap()).run();
                exits.leaving.lock().unwrap().calling -= 1;
                exits.changed.notify_all();
            }
        };
        let name = String::from("ritsu-proto-end");
        let thread = sys::thread::Builder::new().name(name).spawn(run.clone());
        if thread.is_err() {
            run();
        }
    }

    /// The last thing that a worker does for the runtime. `last` runs before the last one counts.
    pub fn leave(&self, worker: usize, workers: usize, last: impl FnOnce()) {
        let mut leaving = self.leaving.lock().unwrap();
        if leaving.workers.len() + 1 == workers {
            drop(leaving);
            last();
            leaving = self.leaving.lock().unwrap();
        }
        leaving.workers.push(worker);
        drop(leaving);
        self.changed.notify_all();
    }

    /// Wait until these workers have left. Returns those that are left at the deadline.
    pub fn workers(&self, workers: &[usize], deadline: Option<Instant>) -> Vec<usize> {
        self.wait(deadline, |leaving| {
            let left = workers.iter().filter(|one| !leaving.workers.contains(one));
            let left: Vec<_> = left.copied().collect();
            (left.is_empty(), left)
        })
    }

    /// Wait until everybody was called, or for the deadline.
    pub fn calls(&self, deadline: Option<Instant>) {
        self.wait(deadline, |leaving| (leaving.calling == 0, ()));
    }

    fn wait<T>(&self, deadline: Option<Instant>, look: impl Fn(&Leaving) -> (bool, T)) -> T {
        let mut leaving = self.leaving.lock().unwrap();
        loop {
            let (is_over, seen) = look(&leaving);
            if is_over {
                return seen;
            }
            let Some(deadline) = deadline else {
                leaving = self.changed.wait(leaving).unwrap();
                continue;
            };
            let rest = deadline.saturating_duration_since(Instant::now());
            if rest.is_zero() {
                return seen;
            }
            leaving = self.changed.wait_timeout(leaving, rest).unwrap().0;
        }
    }
}

/// Wait for the threads of workers that have left. Values of a thread can have destructors that
/// block, and the system knows no limit for such a wait. So with a deadline another thread waits, and
/// after it nobody does.
pub fn join(threads: Vec<sys::thread::JoinHandle<()>>, deadline: Option<Instant>) {
    let all = |threads: Vec<sys::thread::JoinHandle<()>>| {
        for thread in threads {
            let _ = thread.join();
        }
    };
    // The models have no such values.
    let Some(deadline) = deadline.filter(|_| cfg!(not(ritsu_model))) else {
        return all(threads);
    };
    if threads.is_empty() {
        return;
    }
    let (joined, wait) = std::sync::mpsc::channel::<()>();
    let run = move || {
        all(threads);
        drop(joined);
    };
    let name = String::from("ritsu-proto-join");
    // If this cannot start, the threads end alone.
    if std::thread::Builder::new().name(name).spawn(run).is_ok() {
        let _ = wait.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

/// Not the token of the thread, because an executor around it may rely on that.
#[derive(Default)]
struct Alert(Mutex<bool>, Condvar);
impl Wake for Alert {
    fn wake(self: Arc<Self>) {
        *self.0.lock().unwrap() = true;
        self.1.notify_one();
    }
}

/// Block this thread until every roll is done or this moment has come. Call [`refuse`] first.
pub fn wait(rolls: &impl Rolls, bell: &Bell, deadline: Option<Instant>) {
    let alert = Arc::new(Alert::default());
    let waker = Waker::from(alert.clone());
    let mut done = pin!(done(rolls, bell));
    while done
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending()
    {
        let mut rung = alert.0.lock().unwrap();
        while !std::mem::take(&mut *rung) {
            let Some(deadline) = deadline else {
                rung = alert.1.wait(rung).unwrap();
                continue;
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            rung = alert.1.wait_timeout(rung, left).unwrap().0;
        }
    }
}
