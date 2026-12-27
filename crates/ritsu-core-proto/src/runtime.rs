//! Workers with a queue each, whose tasks can move.
//!
//! | Rule | Where |
//! | --- | --- |
//! | A worker takes tasks from the front of its own queue, movable and pinned ones in turn | `Queue::pop` |
//! | A wake or spawn on a worker stays there. One from outside goes to the workers in turn | `Shared::schedule` |
//! | A task that waits behind another one is spare. Only spare work wakes a sleeper | `Queue::spare` |
//! | A worker without work takes half of the movable tasks of another one, at most 32 | `Shared::steal` |
//! | A worker is stuck if it has not ended a turn between two looks. Then its last task can be taken as well | `Shared::rescue` |
//! | No thread holds two queue locks, and none runs code of a user | everywhere |
//!
//! A worker that ends hands everything over first. See `Shared::retire`.
use crate::{
    idle::Idle,
    park::Parker,
    slab::Slab,
    sys::{
        self,
        sync::{
            atomic::{
                AtomicBool, AtomicU32, AtomicUsize,
                Ordering::{Relaxed, SeqCst},
            },
            Arc, Condvar, Mutex, MutexGuard,
        },
    },
    task::{self, Handle, Reference, Runnable, Schedule},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    io,
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

/// Tasks taken from another worker at once.
const HAUL: usize = 32;
/// Turns after which a busy worker looks at one other worker.
const LOOK_AT_PEER: u32 = 32;
/// How long the watching sleeper lets a worker be busy with one turn.
const WATCH: Duration = Duration::from_millis(5);
/// How often in a row the slot for the latest wake is served first.
#[cfg(feature = "wake-slot")]
const STREAK: u8 = 3;

/// What each task knows about the runtime.
pub(crate) struct Header {
    home: Arc<Home>,
    /// Its place in the list of its home. Written once, before anyone else has the
    /// task.
    slot: AtomicU32,
    pinned: bool,
}

/// The worker that lists a task. A task keeps one of these and not the runtime
/// itself, so that spawning on two workers does not share a counter.
pub(crate) struct Home {
    worker: usize,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Queue {
    movable: VecDeque<Runnable<Header>>,
    pinned: VecDeque<Runnable<Header>>,
    #[cfg(feature = "wake-slot")]
    latest: Option<Runnable<Header>>,
    #[cfg(feature = "wake-slot")]
    streak: u8,
    /// Whose turn it is if both queues have tasks.
    pinned_next: bool,
    /// Every task spawned here that has not ended, wherever it is.
    live: Slab<Reference<Header>>,
    pinned_live: usize,
    /// No spawn is accepted any more.
    closing: bool,
    /// The worker has ended. Nothing can be queued any more.
    closed: bool,
}

// Neighbours on one cache line would slow each other down.
#[repr(align(128))]
struct Worker {
    queue: Mutex<Queue>,
    parker: Parker,
    /// Changes with each turn, so that others can see whether this one is stuck.
    turns: AtomicU32,
    /// Movable tasks and all tasks in the queue. Only hints outside the lock.
    movable: AtomicUsize,
    queued: AtomicUsize,
}

pub(crate) struct Shared {
    workers: Box<[Worker]>,
    idle: Idle,
    /// The next worker for a task from outside.
    turn: AtomicUsize,
    closing: AtomicBool,
    /// A sleeper wakes up now and then to look for stuck workers.
    watch: bool,
    watched: AtomicBool,
    /// The number of the watcher plus one while it sleeps without a limit.
    resting: AtomicUsize,
    ended: Mutex<Vec<usize>>,
    end: Condvar,
}

/// All workers of a runtime. Loom has no `Arc` of a slice.
type Homes = std::sync::Arc<[Arc<Home>]>;

/// The current thread as a worker.
struct Current {
    home: Arc<Home>,
    homes: Homes,
    /// A task of this worker that has ended. Its place in the list is cleared with
    /// the next use of the lock.
    ended: Cell<Option<(u32, bool)>>,
}

#[allow(
    clippy::missing_const_for_thread_local,
    reason = "the models do not support it"
)]
mod local {
    use super::*;
    sys::thread_local! {
        pub(super) static CURRENT: RefCell<Option<Rc<Current>>> = RefCell::new(None);
    }
}
use local::CURRENT;

// None outside of a worker, and while the thread ends.
fn current() -> Option<Rc<Current>> {
    CURRENT
        .try_with(|current| current.borrow().clone())
        .ok()
        .flatten()
}

impl Queue {
    fn len(&self) -> usize {
        self.movable() + self.pinned.len()
    }

    fn movable(&self) -> usize {
        #[cfg(feature = "wake-slot")]
        return self.movable.len() + usize::from(self.latest.is_some());
        #[cfg(not(feature = "wake-slot"))]
        self.movable.len()
    }

    /// Whether another worker could take something without taking the only task.
    fn spare(&self) -> bool {
        self.movable() > 0 && self.len() > 1
    }

    fn push(&mut self, task: Runnable<Header>) {
        if task.header().pinned {
            self.pinned.push_back(task);
        } else {
            self.movable.push_back(task);
        }
    }

    /// A task that was woken by this worker.
    fn push_woken(&mut self, task: Runnable<Header>) {
        #[cfg(feature = "wake-slot")]
        if !task.header().pinned {
            if let Some(before) = self.latest.replace(task) {
                self.movable.push_back(before);
            }
            return;
        }
        self.push(task);
    }

    fn pop(&mut self) -> Option<Runnable<Header>> {
        #[cfg(feature = "wake-slot")]
        if self.streak < STREAK || self.movable.is_empty() && self.pinned.is_empty() {
            if let Some(task) = self.latest.take() {
                self.streak = self.streak.saturating_add(1);
                return Some(task);
            }
        }
        #[cfg(feature = "wake-slot")]
        {
            self.streak = 0;
        }
        let pinned = self.pinned_next;
        self.pinned_next = !pinned;
        let (first, second) = if pinned {
            (&mut self.pinned, &mut self.movable)
        } else {
            (&mut self.movable, &mut self.pinned)
        };
        first.pop_front().or_else(|| second.pop_front())
    }

    // The oldest ones, because they have waited longest.
    fn take_half(&mut self) -> Vec<Runnable<Header>> {
        let count = self.movable().div_ceil(2).min(HAUL);
        let from_queue = count.min(self.movable.len());
        #[allow(unused_mut)]
        let mut taken: Vec<_> = self.movable.drain(..from_queue).collect();
        #[cfg(feature = "wake-slot")]
        if taken.len() < count {
            taken.extend(self.latest.take());
        }
        taken
    }

    fn forget(&mut self, (slot, pinned): (u32, bool)) -> Option<Reference<Header>> {
        self.pinned_live -= usize::from(pinned);
        self.live.remove(slot)
    }
}

/// The lock of a queue. The hints are written when it is released.
struct Locked<'a> {
    queue: MutexGuard<'a, Queue>,
    worker: &'a Worker,
}
impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.worker.movable.store(self.queue.movable(), Relaxed);
        self.worker.queued.store(self.queue.len(), Relaxed);
    }
}

impl Worker {
    fn new() -> Self {
        Self {
            queue: Mutex::default(),
            parker: Parker::default(),
            turns: AtomicU32::new(0),
            movable: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
        }
    }

    fn lock(&self) -> Locked<'_> {
        Locked {
            // No code of a user runs under the lock, so it is never poisoned.
            queue: self.queue.lock().unwrap(),
            worker: self,
        }
    }
}

impl Schedule for Header {
    fn schedule(task: Runnable<Self>) {
        // The clone keeps the runtime alive, because the task can end meanwhile.
        let home = task.header().home.clone();
        home.shared.schedule(task);
    }

    fn finished(&self) {
        let place = (self.slot.load(Relaxed), self.pinned);
        if let Some(current) = current() {
            if Arc::ptr_eq(&current.home, &self.home) {
                let Some(before) = current.ended.replace(Some(place)) else {
                    return;
                };
                self.home.forget(before);
                return;
            }
        }
        self.home.forget(place);
    }
}

impl Home {
    fn forget(&self, place: (u32, bool)) {
        let worker = &self.shared.workers[self.worker];
        // The reference is dropped after the lock.
        let _reference = worker.lock().queue.forget(place);
    }
}

impl Shared {
    fn schedule(&self, task: Runnable<Header>) {
        let current = current().filter(|current| std::ptr::eq(&*current.home.shared, self));
        let here = current.map(|current| current.home.worker);
        if task.header().pinned {
            let home = task.header().home.worker;
            if here == Some(home) {
                self.workers[home].lock().queue.push_woken(task);
                return;
            }
            if self.offer(home, task).is_err() {
                // The worker keeps running while a pinned task is alive.
                unreachable!("a pinned task has lost its worker");
            }
            return;
        }
        let Some(here) = here else {
            return self.distribute(task);
        };
        let mut locked = self.workers[here].lock();
        if locked.queue.closed {
            drop(locked);
            return self.distribute(task);
        }
        locked.queue.push_woken(task);
        let spare = locked.queue.spare();
        drop(locked);
        if spare {
            self.call();
        }
    }

    /// Give a task from outside to the workers in turn.
    fn distribute(&self, mut task: Runnable<Header>) {
        let count = self.workers.len();
        let start = self.turn.fetch_add(1, Relaxed);
        for offset in 0..count {
            match self.offer(start.wrapping_add(offset) % count, task) {
                Ok(()) => return,
                Err(back) => task = back,
            }
        }
        // All workers have ended. This thread holds the right and destroys the future.
        drop(task);
    }

    /// Queue a task at a worker that is not the current one.
    fn offer(&self, worker: usize, task: Runnable<Header>) -> Result<(), Runnable<Header>> {
        let mut locked = self.workers[worker].lock();
        if locked.queue.closed {
            return Err(task);
        }
        let pinned = task.header().pinned;
        locked.queue.push(task);
        drop(locked);
        if self.idle.leave(worker) {
            self.workers[worker].parker.unpark();
        } else if !pinned {
            // The worker is busy, and nobody knows for how long.
            self.call();
        }
        Ok(())
    }

    /// Wake one sleeper to look for spare work, unless one is looking already.
    fn call(&self) {
        if let Some(worker) = self.idle.call() {
            self.workers[worker].parker.unpark();
        }
    }

    /// Take tasks from another worker. `last` also takes its only one.
    fn steal(&self, thief: usize, victim: usize, last: bool) -> bool {
        let mut locked = self.workers[victim].lock();
        if !(locked.queue.spare() || last && locked.queue.movable() > 0) {
            return false;
        }
        let taken = locked.queue.take_half();
        drop(locked);
        let mut own = self.workers[thief].lock();
        // Only a worker that still runs steals, so the queue is open.
        own.queue.movable.extend(taken);
        true
    }

    fn others(&self, me: usize) -> impl Iterator<Item = usize> {
        let count = self.workers.len();
        (1..count).map(move |offset| (me + offset) % count)
    }

    fn search(&self, me: usize) -> bool {
        self.others(me).any(|peer| {
            let worker = &self.workers[peer];
            let hint = worker.movable.load(Relaxed) > 0 && worker.queued.load(Relaxed) > 1;
            hint && self.steal(me, peer, false)
        })
    }

    /// Help a worker that is in the same turn as at the last look.
    fn rescue(&self, me: usize, peer: usize, seen: &mut [Option<u32>]) -> bool {
        let turns = self.workers[peer].turns.load(Relaxed);
        let before = seen[peer].replace(turns);
        let stuck = before == Some(turns) && !self.idle.is_asleep(peer);
        stuck && self.steal(me, peer, true)
    }

    /// Sleep until there may be something to do.
    fn sleep(&self, me: usize, seen: &mut [Option<u32>]) {
        self.idle.enter(me);
        // Everything queued before the bit was visible is seen here.
        let found = self.closing.load(SeqCst)
            || self.workers[me].lock().queue.len() > 0
            || self
                .others(me)
                .any(|peer| self.workers[peer].lock().queue.spare());
        if !found {
            if self.watch && !self.watched.swap(true, SeqCst) {
                self.watch(me, seen);
                self.watched.store(false, SeqCst);
            } else {
                self.workers[me].parker.park(None);
            }
        }
        self.idle.leave(me);
        let resting = self.resting.load(SeqCst);
        if resting != 0 && self.resting.swap(0, SeqCst) == resting && resting != me + 1 {
            self.workers[resting - 1].parker.unpark();
        }
    }

    /// Sleep like the others, but look for stuck workers meanwhile. If all sleep for a
    /// whole period, nothing can be stuck, and the first one to wake up calls.
    fn watch(&self, me: usize, seen: &mut [Option<u32>]) {
        let parker = &self.workers[me].parker;
        loop {
            if parker.park(Some(WATCH)) {
                return;
            }
            if self.others(me).any(|peer| self.rescue(me, peer, seen)) {
                return;
            }
            if self.idle.all_asleep() {
                self.resting.swap(me + 1, SeqCst);
                // Whoever wakes up after this look sees that we rest.
                let woken = self.idle.all_asleep() && parker.park(None);
                self.resting.swap(0, SeqCst);
                if woken {
                    return;
                }
            }
        }
    }

    /// One worker, until the runtime closes.
    fn work(&self, current: &Current) {
        let me = current.home.worker;
        let worker = &self.workers[me];
        let mut seen = vec![None; self.workers.len()];
        let mut again = None;
        let mut turn = 0u32;
        while !self.closing.load(Relaxed) {
            turn = turn.wrapping_add(1);
            worker.turns.store(turn, Relaxed);
            if turn.is_multiple_of(LOOK_AT_PEER) && self.workers.len() > 1 {
                let round = (turn / LOOK_AT_PEER) as usize % (self.workers.len() - 1);
                let peer = (me + 1 + round) % self.workers.len();
                self.rescue(me, peer, &mut seen);
            }
            let mut locked = worker.lock();
            let ended = current.ended.take();
            let _reference = ended.and_then(|place| locked.queue.forget(place));
            if let Some(task) = again.take() {
                locked.queue.push(task);
            }
            let next = locked.queue.pop();
            // What is left waits behind the next task.
            let spare = next.is_some() && locked.queue.movable() > 0;
            drop(locked);
            let Some(task) = next else {
                if !self.search(me) {
                    self.sleep(me, &mut seen);
                }
                continue;
            };
            self.idle.found(me);
            if spare {
                self.call();
            }
            again = task.run();
        }
        drop(again);
    }

    /// End a worker. Its tasks are destroyed, here or by whoever runs them. It stays
    /// until its queue is empty and no pinned task is left, because nobody else may
    /// destroy those. From then on others refuse to queue anything here.
    fn retire(&self, current: &Current) {
        let me = current.home.worker;
        let worker = &self.workers[me];
        self.idle.found(me);
        let mut locked = worker.lock();
        locked.queue.closing = true;
        let live: Vec<_> = locked.queue.live.iter().cloned().collect();
        drop(locked);
        live.into_iter().for_each(Reference::abort);
        loop {
            worker
                .turns
                .store(worker.turns.load(Relaxed).wrapping_add(1), Relaxed);
            let mut locked = worker.lock();
            let ended = current.ended.take();
            let _reference = ended.and_then(|place| locked.queue.forget(place));
            let next = locked.queue.pop();
            let done = next.is_none() && locked.queue.pinned_live == 0;
            locked.queue.closed = done;
            drop(locked);
            match next {
                // Every task was aborted. One from another worker may still be polled.
                Some(task) => drop(task),
                None if done => break,
                None => {
                    self.idle.enter(me);
                    if worker.lock().queue.len() == 0 {
                        worker.parker.park(None);
                    }
                    self.idle.leave(me);
                }
            }
        }
        self.ended.lock().unwrap().push(me);
        self.end.notify_all();
    }

    fn close(&self) {
        self.closing.store(true, SeqCst);
        for worker in &self.workers {
            worker.parker.unpark();
        }
    }
}

/// Starts tasks on a runtime from anywhere.
#[derive(Clone)]
pub struct Spawner(Homes);

impl Spawner {
    /// The runtime of the current worker.
    pub fn current() -> Option<Self> {
        current().map(|current| Self(current.homes.clone()))
    }

    fn shared(&self) -> &Shared {
        &self.0[0].shared
    }

    /// Start a task. On a worker of this runtime it stays there until that is busy with
    /// something else. After the shutdown it is cancelled at once.
    pub fn spawn<F>(&self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let shared = self.shared();
        let current = current().filter(|current| std::ptr::eq(&*current.home.shared, shared));
        match current {
            Some(current) => self.start(future, &current.home, false, true),
            None => {
                let next = shared.turn.fetch_add(1, Relaxed) % self.0.len();
                self.start(future, &self.0[next], false, false)
            }
        }
    }

    fn start<F>(&self, future: F, home: &Arc<Home>, pinned: bool, here: bool) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let shared = self.shared();
        let header = Header {
            home: home.clone(),
            slot: AtomicU32::new(0),
            pinned,
        };
        let (task, handle) = task::new(future, header);
        let reference = task.reference();
        let worker = &shared.workers[home.worker];
        let mut locked = worker.lock();
        if locked.queue.closing {
            drop(locked);
            drop(task);
            return handle;
        }
        let slot = locked.queue.live.insert(reference);
        locked.queue.pinned_live += usize::from(pinned);
        task.header().slot.store(slot, Relaxed);
        locked.queue.push(task);
        let spare = locked.queue.spare();
        drop(locked);
        if here {
            if spare {
                shared.call();
            }
        } else if shared.idle.leave(home.worker) {
            worker.parker.unpark();
        } else {
            shared.call();
        }
        handle
    }
}

/// Workers that did not end in time. Each is in a poll or a destructor.
#[derive(Debug, PartialEq, Eq)]
pub struct Stuck {
    /// Their numbers.
    pub workers: Vec<usize>,
}

/// How to build a [`Runtime`].
pub struct Builder {
    workers: usize,
    watch: bool,
}

impl Builder {
    /// A runtime with this many threads, at most 64.
    pub fn new(workers: usize) -> Self {
        Self {
            workers,
            watch: true,
        }
    }

    /// Whether one sleeper looks for stuck workers. Tests turn this off, so that it
    /// cannot hide a lost wake.
    pub fn watch(mut self, watch: bool) -> Self {
        self.watch = watch;
        self
    }

    /// Start the threads.
    pub fn build(self) -> io::Result<Runtime> {
        let shared = Arc::new(Shared {
            workers: (0..self.workers).map(|_| Worker::new()).collect(),
            idle: Idle::new(self.workers),
            turn: AtomicUsize::new(0),
            closing: AtomicBool::new(false),
            watch: self.watch,
            watched: AtomicBool::new(false),
            resting: AtomicUsize::new(0),
            ended: Mutex::default(),
            end: Condvar::new(),
        });
        let homes: Vec<_> = (0..self.workers)
            .map(|worker| {
                Arc::new(Home {
                    worker,
                    shared: shared.clone(),
                })
            })
            .collect();
        let homes: Homes = homes.into();
        let mut runtime = Runtime {
            spawner: Spawner(homes.clone()),
            threads: Vec::new(),
        };
        for home in homes.iter() {
            let current = (home.clone(), homes.clone());
            let name = format!("ritsu-proto-{}", home.worker);
            let thread = sys::thread::Builder::new()
                .name(name)
                .spawn(move || run_worker(current.0, current.1));
            // An error drops the runtime, which ends the threads before this one.
            runtime.threads.push(Some(thread?));
        }
        Ok(runtime)
    }
}

fn run_worker(home: Arc<Home>, homes: Homes) {
    /// Without its worker a pinned task could never be destroyed.
    struct Fatal;
    impl Drop for Fatal {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("ritsu: a worker failed");
                std::process::abort();
            }
        }
    }
    let _fatal = Fatal;
    let current = Rc::new(Current {
        home,
        homes,
        ended: Cell::new(None),
    });
    CURRENT.with(|slot| *slot.borrow_mut() = Some(current.clone()));
    let shared = current.home.shared.clone();
    shared.work(&current);
    shared.retire(&current);
    // From here on this thread counts as outside.
    CURRENT.with(|slot| slot.borrow_mut().take());
}

/// The threads of a runtime. Dropping it cancels all tasks and waits for the workers.
pub struct Runtime {
    spawner: Spawner,
    threads: Vec<Option<sys::thread::JoinHandle<()>>>,
}

impl Runtime {
    /// Start tasks from other threads.
    pub fn spawner(&self) -> Spawner {
        self.spawner.clone()
    }

    /// See [`Spawner::spawn`].
    pub fn spawn<F>(&self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawner.spawn(future)
    }

    /// Run a future on this thread until it is ready. The tasks it spawns run on the
    /// workers.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        block_on(future)
    }

    /// Cancel all tasks and wait for the workers for at most this time. A worker that
    /// is still inside code of a user is reported, and its thread is left alone.
    pub fn shutdown(mut self, limit: Duration) -> Result<(), Stuck> {
        self.end(Some(limit))
    }

    fn end(&mut self, limit: Option<Duration>) -> Result<(), Stuck> {
        let shared = self.spawner.shared();
        shared.close();
        if let Some(current) = current() {
            if std::ptr::eq(&*current.home.shared, shared) {
                // A worker cannot wait for itself. All of them end once this task returns.
                self.threads.clear();
                let workers = vec![current.home.worker];
                return Err(Stuck { workers });
            }
        }
        let started = self.threads.len();
        let deadline = limit.map(|limit| Instant::now() + limit);
        let mut ended = shared.ended.lock().unwrap();
        while ended.len() < started {
            let Some(deadline) = deadline else {
                ended = shared.end.wait(ended).unwrap();
                continue;
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            ended = shared.end.wait_timeout(ended, left).unwrap().0;
        }
        let ended = ended.clone();
        let mut stuck = Stuck { workers: vec![] };
        for (worker, thread) in self.threads.drain(..).enumerate() {
            let Some(thread) = thread else { continue };
            if ended.contains(&worker) {
                let _ = thread.join();
            } else {
                stuck.workers.push(worker);
            }
        }
        if stuck.workers.is_empty() {
            Ok(())
        } else {
            Err(stuck)
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            let _ = self.end(None);
        }
    }
}

struct Signal(Parker);
impl Wake for Signal {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        self.0.unpark();
    }
}

/// Run a future on this thread until it is ready.
///
/// Inside a task this blocks the worker. Meanwhile the thread counts as outside, so
/// that what the future starts goes to all workers in turn, and others take the tasks
/// of the blocked worker. A runtime with a single worker would wait forever for them.
pub fn block_on<F: Future>(future: F) -> F::Output {
    struct Outside(Option<Rc<Current>>);
    impl Drop for Outside {
        fn drop(&mut self) {
            CURRENT.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let _outside = Outside(CURRENT.with(|slot| slot.borrow_mut().take()));
    let signal = std::sync::Arc::new(Signal(Parker::default()));
    let waker = Waker::from(signal.clone());
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        signal.0.park(None);
    }
}
