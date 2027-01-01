//! A world outside the program, for a scheduler together with its driver.
//!
//! Workers are threads of Shuttle. They wait in a [`Queue`] in place of epoll or
//! kqueue, use [`Socket`]s that live in memory and read a clock that only the test
//! moves. One seed fixes the order of the threads, the order of the events and
//! their faults. See `simulate!`.
//!
//! `ritsu::sim` and `ritsu::time::TestClock` are for users. They sit on top of the
//! real scheduler, and this replaces what is below it.
use crate::Rng;
use shuttle::sync::{Condvar, Mutex, MutexGuard};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc, OnceLock, Weak,
    },
    time::{Duration, Instant},
};

/// How often events misbehave, in percent.
#[derive(Clone, Copy, Debug, Default)]
pub struct Faults {
    /// Arrives any time later, and after others.
    pub late: usize,
    /// Arrives once more, when there may be nothing to do.
    pub repeated: usize,
    /// Never arrives. No kernel does that. It is a control: a test that passes
    /// with it does not notice a stuck task.
    pub lost: usize,
    /// [`Queue::wait`] returns without an event, a deadline or a notification.
    pub spurious: usize,
    /// [`Socket::try_read`] returns less than there is, and no event follows for
    /// the rest. Urgent data does that to a TCP socket.
    pub short: usize,
}

/// An edge: something changed since the last event of this socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Given to [`Queue::add`].
    pub key: u64,
    /// There may be data or the end of the stream.
    pub readable: bool,
    /// There may be room, or the peer is gone.
    pub writable: bool,
    /// The stream has ended. Data can still be there. This is the state when the
    /// event is taken from the queue, so an end that comes later is a new event.
    pub closed: bool,
}

#[derive(Default)]
struct End {
    // Bytes that this end can read.
    inbox: VecDeque<u8>,
    // The other end sends no more.
    finished: bool,
    // Queue, key and a number that tells registrations apart.
    registration: Option<(usize, u64, u64)>,
}

#[derive(Default)]
struct Pending {
    // With the socket that each belongs to.
    events: Vec<(usize, Event)>,
    notified: bool,
}

struct State {
    rng: Rng,
    faults: Faults,
    capacity: Vec<usize>,
    // Ends n and n ^ 1 are connected.
    ends: Vec<End>,
    queues: Vec<Pending>,
    registrations: u64,
    now: Instant,
    // Deadlines of the threads that wait, with None for no deadline.
    waits: Vec<Option<Instant>>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// The clock, the sockets and the event queues of one run. Clones share them.
#[derive(Clone)]
pub struct World(Arc<Shared>);

thread_local! {
    // Shuttle runs all threads of a test on one thread of the system.
    static CURRENT: RefCell<Weak<Shared>> = const { RefCell::new(Weak::new()) };
}

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// The time of the current world. It stands still if there is none.
pub fn now() -> Instant {
    let world = CURRENT.with_borrow(Weak::upgrade);
    world.map_or_else(start, |world| World(world).now())
}

impl World {
    /// Create a world and make it the current one.
    pub fn new(seed: u64, faults: Faults) -> Self {
        let world = Self(Arc::new(Shared {
            state: Mutex::new(State {
                rng: Rng::new(seed),
                faults,
                capacity: Vec::new(),
                ends: Vec::new(),
                queues: Vec::new(),
                registrations: 0,
                now: start(),
                waits: Vec::new(),
            }),
            changed: Condvar::new(),
        }));
        CURRENT.set(Arc::downgrade(&world.0));
        world
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap()
    }

    /// The time on the clock. It never moves by itself.
    pub fn now(&self) -> Instant {
        self.state().now
    }

    /// Move the clock.
    pub fn advance(&self, by: Duration) {
        self.state().now += by;
        self.0.changed.notify_all();
    }

    /// Move the clock to the earliest deadline of a waiting thread. Returns false
    /// if none waits with a later one than now.
    pub fn advance_to_next(&self) -> bool {
        self.advance_until(None)
    }

    // Not past `end`.
    fn advance_until(&self, end: Option<Instant>) -> bool {
        let mut state = self.state();
        let soon = |due: Instant| due > state.now && end.is_none_or(|end| due < end);
        let next = state.waits.iter().flatten().filter(|&&due| soon(due)).min();
        let Some(&next) = next else {
            return false;
        };
        state.now = next;
        drop(state);
        self.0.changed.notify_all();
        true
    }

    /// Block until this many threads wait in queues. They can still have events
    /// on the way if some are late.
    pub fn until_waiting(&self, threads: usize) {
        let mut state = self.state();
        while state.waits.len() < threads {
            state = self.0.changed.wait(state).unwrap();
        }
    }

    /// Block until every wait whose deadline has passed is over.
    pub fn until_expired(&self) {
        let mut state = self.state();
        while state.waits.iter().flatten().any(|&due| due <= state.now) {
            state = self.0.changed.wait(state).unwrap();
        }
    }

    /// Two connected sockets. Each direction holds up to `capacity` bytes.
    pub fn pair(&self, capacity: usize) -> (Socket, Socket) {
        assert!(capacity > 0, "a socket needs room for a byte");
        let mut state = self.state();
        let end = state.ends.len();
        state.ends.extend([End::default(), End::default()]);
        state.capacity.push(capacity);
        drop(state);
        let socket = |end| Socket {
            world: self.clone(),
            end,
        };
        (socket(end), socket(end + 1))
    }

    // Tell the owner of a socket that something changed.
    fn edge(&self, mut state: MutexGuard<'_, State>, end: usize, readable: bool, writable: bool) {
        let Some((queue, key, registration)) = state.ends[end].registration else {
            return;
        };
        let event = Event {
            key,
            readable,
            writable,
            closed: false,
        };
        let faults = state.faults;
        let copies = 1 + usize::from(state.rng.chance(faults.repeated));
        let mut later = Vec::new();
        for copy in 0..copies {
            if copy == 0 && state.rng.chance(faults.lost) {
                continue;
            }
            // A repeated event merges with the first unless it comes later.
            if copy > 0 || state.rng.chance(faults.late) {
                later.push(state.rng.below(8));
            } else {
                state.queues[queue].add(end, event);
            }
        }
        drop(state);
        self.0.changed.notify_all();
        for turns in later {
            let world = self.clone();
            shuttle::thread::spawn(move || {
                (0..turns).for_each(|_| shuttle::thread::yield_now());
                let mut state = world.state();
                // A removed socket sends no more events.
                let current = state.ends[end].registration;
                if current.is_some_and(|(_, _, number)| number == registration) {
                    state.queues[queue].add(end, event);
                }
                drop(state);
                world.0.changed.notify_all();
            });
        }
    }
}

/// A deadline published to the simulated clock for the lifetime of this guard.
/// It counts like a wait in a [`Queue`], but does not block the caller.
pub struct Due {
    world: World,
    deadline: Instant,
}

impl Due {
    /// Register the deadline in the current [`World`].
    ///
    /// # Panics
    /// Panics if there is none.
    pub fn new(due: Instant) -> Self {
        let world = World(
            CURRENT
                .with_borrow(Weak::upgrade)
                .expect("create a sim::World first"),
        );
        world.state().waits.push(Some(due));
        world.0.changed.notify_all();
        Self {
            world,
            deadline: due,
        }
    }
}

impl Drop for Due {
    fn drop(&mut self) {
        let mut state = self.world.state();
        let own = state
            .waits
            .iter()
            .position(|&wait| wait == Some(self.deadline));
        state.waits.swap_remove(own.expect("registered above"));
        drop(state);
        self.world.0.changed.notify_all();
    }
}

/// Bound clock turns, including turns with no deadline to advance to. Several successive
/// stalls can leave only the clock running: the_driver_hides_no_task, seed 20816008180,
/// finished on turn 5,045 in its third order. Keep a finite margin above that replay.
const PATIENCE: usize = 8_000;
/// How long a program can last. A timer that is due later does not fire.
const HORIZON: Duration = Duration::from_secs(60);

/// A thread that moves the clock whenever somebody waits for it. A program that hangs would
/// otherwise go on forever, because time passes for its other threads.
pub struct Clock {
    done: Arc<AtomicBool>,
    // Shuttle does not switch at this lock.
    promise: Arc<std::sync::Mutex<String>>,
    thread: shuttle::thread::JoinHandle<()>,
}

impl Clock {
    /// Start it. After a long time the run fails with the promise that was stated last and the
    /// state of the program.
    pub fn start(world: &World, state: impl Fn() -> String + Send + 'static) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let promise = Arc::new(std::sync::Mutex::new(String::from("it ends")));
        let (stop, world, stated) = (done.clone(), world.clone(), promise.clone());
        let end = world.now() + HORIZON;
        let thread = shuttle::thread::spawn(move || {
            for step in 0.. {
                if stop.load(SeqCst) {
                    return;
                }
                let promise = || stated.lock().unwrap().clone();
                assert!(step < PATIENCE, "not kept: {}\n{}", promise(), state());
                world.advance_until(Some(end));
                shuttle::thread::yield_now();
            }
        });
        Self {
            done,
            promise,
            thread,
        }
    }

    /// What the program waits for from now on.
    pub fn expect(&self, promise: impl Into<String>) {
        *self.promise.lock().unwrap() = promise.into();
    }

    /// The program has ended.
    pub fn stop(self) {
        self.done.store(true, SeqCst);
        self.thread.join().unwrap();
    }
}

impl Pending {
    // A kernel keeps one entry for each socket.
    fn add(&mut self, end: usize, event: Event) {
        match self.events.iter_mut().find(|(old, _)| *old == end) {
            Some((_, old)) => {
                old.readable |= event.readable;
                old.writable |= event.writable;
            }
            None => self.events.push((end, event)),
        }
    }
}

/// Stands for an epoll or kqueue descriptor. Several threads can wait in one queue,
/// and a program can have several queues.
#[derive(Clone)]
pub struct Queue {
    world: World,
    queue: usize,
}

impl Default for Queue {
    fn default() -> Self {
        Self::new()
    }
}

impl Queue {
    /// Create a queue in the current [`World`].
    ///
    /// # Panics
    /// Panics if there is none.
    pub fn new() -> Self {
        let world = CURRENT.with_borrow(Weak::upgrade);
        let world = World(world.expect("create a sim::World first"));
        let mut state = world.state();
        state.queues.push(Pending::default());
        let queue = state.queues.len() - 1;
        drop(state);
        Self { world, queue }
    }

    /// Report the edges of a socket here, starting with its present state. A second call replaces the first, also
    /// if that was for another queue.
    pub fn add(&self, socket: &Socket, key: u64) {
        socket.leave();
        let mut state = self.world.state();
        state.registrations += 1;
        let number = state.registrations;
        state.ends[socket.end].registration = Some((self.queue, key, number));
        let (readable, writable) = state.readiness(socket.end);
        if readable || writable {
            self.world.edge(state, socket.end, readable, writable);
        }
    }

    /// Stop reporting a socket. Later calls of [`Queue::wait`] return no event of
    /// it, but another thread can still hold one from an earlier call.
    pub fn remove(&self, socket: &Socket) {
        socket.leave();
    }

    /// Replace `events` with one or more new ones, in any order. Returns without
    /// any at the deadline or after [`Queue::notify`]. A deadline that has passed
    /// means a look without blocking.
    ///
    /// Several threads can wait at once. Each event goes to one of them.
    pub fn wait(&self, events: &mut Vec<Event>, deadline: Option<Instant>) {
        events.clear();
        let mut state = self.world.state();
        state.waits.push(deadline);
        self.world.0.changed.notify_all();
        loop {
            let expired = deadline.is_some_and(|due| due <= state.now);
            let State {
                queues,
                rng,
                ends,
                faults,
                ..
            } = &mut *state;
            let pending = &mut queues[self.queue];
            let spurious = rng.chance(faults.spurious);
            let notified = !spurious && std::mem::take(&mut pending.notified);
            if !spurious && !pending.events.is_empty() {
                // A small buffer leaves events for the next call or thread.
                for _ in 0..=rng.below(pending.events.len()) {
                    let next = rng.below(pending.events.len());
                    let (end, mut event) = pending.events.swap_remove(next);
                    event.closed = ends[end].finished;
                    events.push(event);
                }
            }
            if spurious || notified || expired || !events.is_empty() {
                let own = state.waits.iter().position(|&wait| wait == deadline);
                state.waits.swap_remove(own.expect("registered above"));
                drop(state);
                self.world.0.changed.notify_all();
                return;
            }
            state = self.world.0.changed.wait(state).unwrap();
        }
    }

    /// Make one present or future [`Queue::wait`] return, and only one. Repeated
    /// calls merge until then, as with an eventfd.
    pub fn notify(&self) {
        self.world.state().queues[self.queue].notified = true;
        self.world.0.changed.notify_all();
    }
}

impl State {
    fn readiness(&self, end: usize) -> (bool, bool) {
        let (own, peer) = (&self.ends[end], &self.ends[end ^ 1]);
        let room = peer.inbox.len() < self.capacity[end / 2];
        (!own.inbox.is_empty() || own.finished, room || own.finished)
    }
}

/// One end of a stream in memory. Dropping it closes both directions.
pub struct Socket {
    world: World,
    end: usize,
}

impl Socket {
    /// Take what is there, up to the size of the buffer. Zero is the end. A shorter
    /// result means that nothing more is there, except with [`Faults::short`].
    ///
    /// # Errors
    /// `WouldBlock` if there is nothing yet.
    pub fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut state = self.world.state();
        let full = state.ends[self.end].inbox.len() == state.capacity[self.end / 2];
        let own = &mut state.ends[self.end];
        if own.inbox.is_empty() && !own.finished && !buffer.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let mut count = own.inbox.len().min(buffer.len());
        if count > 1 {
            let State { rng, faults, .. } = &mut *state;
            if rng.chance(faults.short) {
                count = 1 + rng.below(count - 1);
            }
        }
        let own = &mut state.ends[self.end];
        for (slot, byte) in buffer.iter_mut().zip(own.inbox.drain(..count)) {
            *slot = byte;
        }
        if full && count > 0 {
            self.world.edge(state, self.end ^ 1, false, true);
        }
        Ok(count)
    }

    /// Send what fits.
    ///
    /// # Errors
    /// `WouldBlock` if there is no room, and `BrokenPipe` if the peer is gone.
    pub fn try_write(&self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.world.state();
        if state.ends[self.end].finished {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let peer = self.end ^ 1;
        let room = state.capacity[self.end / 2] - state.ends[peer].inbox.len();
        let count = room.min(bytes.len());
        if count == 0 && !bytes.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        state.ends[peer].inbox.extend(&bytes[..count]);
        if count > 0 {
            self.world.edge(state, peer, true, false);
        }
        Ok(count)
    }

    fn leave(&self) {
        let mut state = self.world.state();
        let old = state.ends[self.end].registration.take();
        if let Some((queue, ..)) = old {
            state.queues[queue]
                .events
                .retain(|(end, _)| *end != self.end);
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // After a failure the lock can be poisoned or the run be over.
        if std::thread::panicking() {
            return;
        }
        self.leave();
        let mut state = self.world.state();
        state.ends[self.end ^ 1].finished = true;
        self.world.edge(state, self.end ^ 1, true, true);
    }
}
