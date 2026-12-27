//! Parking in a readiness queue. The token and the watchdog handshake are the
//! production code. The kernel queue and the moves of a socket are modeled.
#![forbid(unsafe_code)]
use loom::{
    sync::{
        atomic::{self, AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
};
#[path = "../../src/io/parker.rs"]
#[allow(dead_code)]
mod parker;
use parker::{Occupancy, Rest, Token};
#[path = "../../src/io/plain.rs"]
#[allow(dead_code)]
mod plain;
use plain::Plain;
use std::collections::BTreeMap;
include!("../../src/io/deadline_steps.rs");
macro_rules! items { ($($i:item)*) => { $($i)* }; }
deadline_steps!(items);

/// Events stay queued until one waiter takes them, as in epoll and kqueue.
#[derive(Default)]
struct Kernel {
    pending: Mutex<Pending>,
    changed: Condvar,
}
#[derive(Default, Clone, Copy)]
struct Pending {
    interrupt: bool,
    socket: bool,
}
impl Kernel {
    fn interrupt(&self) {
        self.pending.lock().unwrap().interrupt = true;
        self.changed.notify_all();
    }
    fn arrive(&self) {
        self.pending.lock().unwrap().socket = true;
        self.changed.notify_all();
    }
    fn poll(&self) -> Pending {
        std::mem::take(&mut *self.pending.lock().unwrap())
    }
    fn wait(&self) -> Pending {
        let mut pending = self.pending.lock().unwrap();
        while !pending.interrupt && !pending.socket {
            pending = self.changed.wait(pending).unwrap();
        }
        std::mem::take(&mut *pending)
    }
}

/// Three threads need a bound. Two run without one.
fn bounded(test: impl Fn() + Send + Sync + 'static) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(3);
    model.check(test);
}

struct Owner {
    token: Token,
    plain: Plain,
    kernel: Kernel,
    // A task published by a waker, and one made ready by a socket event.
    // Relaxed, so that only the token can make them visible.
    published: [AtomicBool; 2],
    delivered: AtomicBool,
}
impl Owner {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            token: Token::new(),
            plain: Plain::new(),
            kernel: Kernel::default(),
            published: [AtomicBool::new(false), AtomicBool::new(false)],
            delivered: AtomicBool::new(false),
        })
    }
    fn wake(&self, id: usize) {
        self.published[id].store(true, Ordering::Relaxed);
        self.unpark();
    }
    fn unpark(&self) {
        if self.token.notify() && !self.plain.wake() {
            self.kernel.interrupt();
        }
    }
    /// Without sockets and timers the owner sleeps beside its queue.
    fn park_plain(&self) {
        self.plain.choose(true);
        if self.token.prepare() {
            self.plain.sleep(&self.token);
            self.token.resume();
        }
    }
    fn deliver(&self, events: Pending) {
        if events.socket {
            self.delivered.store(true, Ordering::Relaxed);
            self.unpark();
        }
    }
    fn park(&self) {
        self.plain.choose(false);
        if self.token.prepare() {
            let events = self.kernel.wait();
            self.token.resume();
            self.deliver(events);
        }
    }
    /// Between two turns, without sleeping.
    fn look(&self) {
        let events = self.kernel.poll();
        self.deliver(events);
    }
    fn until(&self, done: impl Fn(&Self) -> bool) {
        while !done(self) {
            self.park();
        }
    }
    fn has(&self, id: usize) -> bool {
        self.published[id].load(Ordering::Relaxed)
    }
}

#[test]
fn one_waker_races_with_parking() {
    loom::model(|| {
        let owner = Owner::new();
        let waker = {
            let owner = owner.clone();
            thread::spawn(move || owner.wake(0))
        };
        owner.until(|o| o.has(0));
        waker.join().unwrap();
    });
}

#[test]
fn two_wakers_race_with_two_parks() {
    bounded(|| {
        let owner = Owner::new();
        let wakers: Vec<_> = (0..2)
            .map(|id| {
                let owner = owner.clone();
                thread::spawn(move || owner.wake(id))
            })
            .collect();
        owner.until(|o| o.has(0));
        owner.until(|o| o.has(1));
        for waker in wakers {
            waker.join().unwrap();
        }
    });
}

#[test]
fn two_wakers_race_with_sleeps_beside_the_queue() {
    bounded(|| {
        let owner = Owner::new();
        let wakers: Vec<_> = (0..2)
            .map(|id| {
                let owner = owner.clone();
                thread::spawn(move || owner.wake(id))
            })
            .collect();
        while !owner.has(0) || !owner.has(1) {
            owner.park_plain();
        }
        for waker in wakers {
            waker.join().unwrap();
        }
        assert!(!owner.kernel.poll().interrupt, "a useless system call");
    });
}

// A waker sees the owner parked in its queue. An event ends that sleep, the
// socket goes away and the owner sleeps beside the queue before the waker
// reads where. Its signal may go to either sleep.
#[test]
fn a_late_waker_meets_the_next_sleep_beside_the_queue() {
    bounded(|| {
        let owner = Owner::new();
        let waker = {
            let owner = owner.clone();
            thread::spawn(move || owner.wake(0))
        };
        let socket = {
            let owner = owner.clone();
            thread::spawn(move || owner.kernel.arrive())
        };
        owner.until(|o| o.delivered.load(Ordering::Relaxed));
        while !owner.has(0) {
            owner.park_plain();
        }
        waker.join().unwrap();
        socket.join().unwrap();
    });
}

// The other way round. The task of the first waker registers a socket.
#[test]
fn a_late_waker_meets_the_next_sleep_in_the_queue() {
    bounded(|| {
        let owner = Owner::new();
        let wakers: Vec<_> = (0..2)
            .map(|id| {
                let owner = owner.clone();
                thread::spawn(move || owner.wake(id))
            })
            .collect();
        while !owner.has(0) {
            owner.park_plain();
        }
        owner.until(|o| o.has(1));
        for waker in wakers {
            waker.join().unwrap();
        }
    });
}

#[test]
fn a_waker_and_an_event_race_with_parking() {
    bounded(|| {
        let owner = Owner::new();
        let waker = {
            let owner = owner.clone();
            thread::spawn(move || owner.wake(0))
        };
        let socket = {
            let owner = owner.clone();
            thread::spawn(move || owner.kernel.arrive())
        };
        owner.until(|o| o.has(0) && o.delivered.load(Ordering::Relaxed));
        waker.join().unwrap();
        socket.join().unwrap();
    });
}

// A look can take the interrupt of a waker that saw an earlier park, or one
// that is about to be sent. The next park must still end.
#[test]
fn looks_between_turns_race_with_a_waker_and_an_event() {
    bounded(|| {
        let owner = Owner::new();
        let waker = {
            let owner = owner.clone();
            thread::spawn(move || owner.wake(0))
        };
        let socket = {
            let owner = owner.clone();
            thread::spawn(move || owner.kernel.arrive())
        };
        while !owner.has(0) || !owner.delivered.load(Ordering::Relaxed) {
            owner.park();
            owner.look();
        }
        waker.join().unwrap();
        socket.join().unwrap();
    });
}

// The owner registers while another thread removes an older socket. Then it
// must look between turns. An earlier interrupt can be left in the queue.
#[test]
fn an_owner_sees_its_registration_beside_a_removal() {
    bounded(|| {
        let owner = Owner::new();
        let table = Arc::new((Mutex::new(1), Occupancy::new()));
        table.1.set(1);
        let change = |table: &(Mutex<usize>, Occupancy), add: bool| {
            let mut live = table.0.lock().unwrap();
            *live = if add { *live + 1 } else { *live - 1 };
            table.1.set(*live);
        };
        let remover = {
            let table = table.clone();
            thread::spawn(move || change(&table, false))
        };
        let waker = {
            let owner = owner.clone();
            thread::spawn(move || owner.wake(0))
        };
        // Turns without a look, then the first registration.
        owner.until(|o| o.has(0));
        change(&table, true);
        owner.kernel.arrive();
        assert!(!table.1.vacant(), "skipped the look at a live socket");
        owner.look();
        assert!(owner.delivered.load(Ordering::Relaxed));
        remover.join().unwrap();
        waker.join().unwrap();
        change(&table, false);
        assert!(table.1.vacant());
    });
}

// The reactor thread decided to relieve the owner just before it parked. It
// can take a socket event and the interrupt of a waker.
#[test]
fn relief_races_with_parking_and_a_waker() {
    bounded(|| {
        let owner = Owner::new();
        owner.kernel.arrive();
        let relief = {
            let owner = owner.clone();
            thread::spawn(move || {
                let events = owner.kernel.poll();
                owner.deliver(events);
                if events.interrupt {
                    owner.kernel.interrupt();
                }
            })
        };
        let waker = {
            let owner = owner.clone();
            thread::spawn(move || owner.wake(0))
        };
        owner.until(|o| o.has(0));
        owner.until(|o| o.delivered.load(Ordering::Relaxed));
        relief.join().unwrap();
        waker.join().unwrap();
    });
}

/// The timers of an owner and the alarm that ends its sleep. The steps of the
/// store and the token are production code. Time is a counter.
struct Timers {
    owner: Arc<Owner>,
    store: Mutex<BTreeMap<(u64, u64), usize>>,
    count: Occupancy,
    // The time, and when the alarm goes off. It uses the interrupt's token.
    clock: Mutex<(u64, Option<u64>)>,
}
impl Timers {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            owner: Owner::new(),
            store: Mutex::new(BTreeMap::new()),
            count: Occupancy::new(),
            clock: Mutex::new((0, None)),
        })
    }
    fn now(&self) -> u64 {
        self.clock.lock().unwrap().0
    }
    fn pass(&self, now: u64) {
        let mut clock = self.clock.lock().unwrap();
        clock.0 = now;
        if clock.1.is_some_and(|at| at <= now) {
            clock.1 = None;
            self.owner.kernel.interrupt();
        }
    }
    fn arm(&self, due: u64) {
        let mut clock = self.clock.lock().unwrap();
        clock.1 = Some(due);
        if due <= clock.0 {
            clock.1 = None;
            self.owner.kernel.interrupt();
        }
    }
    fn change<T>(&self, change: impl FnOnce(&mut BTreeMap<(u64, u64), usize>) -> T) -> T {
        let mut store = self.store.lock().unwrap();
        let value = change(&mut store);
        self.count.set(store.len());
        value
    }
    /// Owner only. The value is the task to wake.
    fn add(&self, key: (u64, u64), task: usize) {
        self.change(|store| update_timer(store, key, task, false));
        assert!(!self.count.vacant());
    }
    fn cancel(&self, key: (u64, u64)) -> bool {
        self.change(|store| remove_timer(store, key)).is_some()
    }
    fn expire(&self, now: u64) {
        while !self.count.vacant() {
            let Some(task) = self.change(|store| check_clock(store, now).1) else {
                return;
            };
            self.owner.wake(task);
        }
    }
    /// The production order: token, next deadline, alarm, wait.
    fn park(&self, alarm: &mut Option<u64>) {
        let owner = &self.owner;
        if owner.token.prepare() {
            let head = if self.count.vacant() {
                None
            } else {
                deadline_head(&self.store.lock().unwrap())
            };
            let now = self.now();
            let events = match head {
                Some((due, _)) if due <= now => owner.kernel.poll(),
                head => {
                    if let Some((due, _)) = head {
                        *alarm = alarm.filter(|&at| at > now);
                        if advance_sleep(alarm, due) {
                            self.arm(due);
                        }
                    }
                    owner.kernel.wait()
                }
            };
            owner.token.resume();
            owner.deliver(events);
        }
        self.expire(self.now());
    }
}

// The peer cancels the timer that the owner sleeps for, or one that is just
// firing. The later one must still end a sleep, beside a wake of a task.
#[test]
fn a_deadline_ends_the_sleep_beside_a_cancellation_and_a_waker() {
    bounded(|| {
        let timers = Timers::new();
        timers.add((1, 1), 1);
        timers.add((2, 2), 0);
        let peer = {
            let timers = timers.clone();
            thread::spawn(move || {
                timers.pass(1);
                timers.cancel((1, 1))
            })
        };
        let time = {
            let timers = timers.clone();
            thread::spawn(move || {
                let cancelled = peer.join().unwrap();
                timers.pass(2);
                cancelled
            })
        };
        let mut alarm = None;
        while !timers.owner.has(0) {
            timers.park(&mut alarm);
        }
        assert!(timers.now() == 2, "fired early");
        // Exactly one of the two got the first timer.
        assert_ne!(time.join().unwrap(), timers.owner.has(1));
        assert!(timers.count.vacant());
    });
}

#[test]
fn a_remote_wake_races_with_a_deadline() {
    bounded(|| {
        let timers = Timers::new();
        let waker = {
            let timers = timers.clone();
            thread::spawn(move || timers.owner.wake(1))
        };
        let time = {
            let timers = timers.clone();
            thread::spawn(move || timers.pass(1))
        };
        let mut alarm = None;
        // The task that was woken registers the timer, so the owner may
        // already have slept without one.
        while !timers.owner.has(1) {
            timers.park(&mut alarm);
        }
        timers.add((1, 1), 0);
        while !timers.owner.has(0) {
            timers.park(&mut alarm);
        }
        waker.join().unwrap();
        time.join().unwrap();
    });
}

// The watchdog decided to help just before the owner parked. It can take the
// alarm and the timer.
#[test]
fn relief_races_with_a_sleep_until_a_deadline() {
    bounded(|| {
        let timers = Timers::new();
        timers.add((1, 1), 0);
        let relief = {
            let timers = timers.clone();
            thread::spawn(move || {
                let events = timers.owner.kernel.poll();
                timers.owner.deliver(events);
                if events.interrupt {
                    timers.owner.kernel.interrupt();
                }
                timers.expire(timers.now());
            })
        };
        let time = {
            let timers = timers.clone();
            thread::spawn(move || timers.pass(1))
        };
        let mut alarm = None;
        while !timers.owner.has(0) {
            timers.park(&mut alarm);
        }
        relief.join().unwrap();
        time.join().unwrap();
        assert!(timers.count.vacant());
    });
}

// The owner wakes up and stays in one task. The watchdog must not rest.
#[test]
fn an_owner_leaving_park_ends_the_rest() {
    loom::model(|| {
        let token = Arc::new(Token::new());
        let rest = Arc::new(Rest::new());
        let watchdog = Arc::new(Kernel::default());
        assert!(token.prepare());
        let owner = {
            let (token, rest, watchdog) = (token.clone(), rest.clone(), watchdog.clone());
            thread::spawn(move || {
                token.resume();
                if rest.disturb() {
                    watchdog.interrupt();
                }
            })
        };
        // Two rests, because an early interrupt can end the first one.
        while rest.begin(|| token.parked()) {
            watchdog.wait();
            rest.end();
        }
        assert!(!token.parked());
        owner.join().unwrap();
    });
}

// A newly attended owner can be active without ever parking. The scan
// must either observe that change or receive the owner's interrupt.
#[test]
fn attending_an_idle_queue_disturbs_a_sleeping_watchdog() {
    loom::model(|| {
        let rest = Arc::new(Rest::new());
        let attended = Arc::new(AtomicBool::new(false));
        let watchdog = Arc::new(Kernel::default());
        let owner = {
            let attended = attended.clone();
            let rest = rest.clone();
            let watchdog = watchdog.clone();
            thread::spawn(move || {
                attended.store(true, Ordering::SeqCst);
                if rest.disturb() {
                    watchdog.interrupt();
                }
            })
        };
        if rest.begin(|| !attended.load(Ordering::SeqCst)) {
            assert!(watchdog.wait().interrupt);
            assert!(rest.end());
        }
        owner.join().unwrap();
        assert!(attended.load(Ordering::SeqCst));
    });
}

// Both owners can pass the load in disturb before either exchanges.
// One interrupt must cover both departures if the scan accepts the rest.
#[test]
fn two_owners_compete_for_one_watchdog_interrupt() {
    bounded(|| {
        let rest = Arc::new(Rest::new());
        let tokens = Arc::new([Token::new(), Token::new()]);
        let watchdog = Arc::new(Kernel::default());
        let mut owners = Vec::new();
        for index in 0..2 {
            assert!(tokens[index].prepare());
            let tokens = tokens.clone();
            let rest = rest.clone();
            let watchdog = watchdog.clone();
            owners.push(thread::spawn(move || {
                tokens[index].resume();
                let won = rest.disturb();
                if won {
                    watchdog.interrupt();
                }
                won
            }));
        }
        let sleeping = rest.begin(|| tokens.iter().all(Token::parked));
        if sleeping {
            assert!(watchdog.wait().interrupt);
            assert!(rest.end());
        }
        let mut claims = 0;
        for owner in owners {
            claims += usize::from(owner.join().unwrap());
        }
        assert!(claims <= 1);
        assert_eq!(watchdog.poll().interrupt, !sleeping && claims == 1);
    });
}

// Where the descriptor is registered. HERE and THREAD are always served, OWNER
// only by a thread that stays. An event for a queue without owner reaches nobody.
const HERE: usize = 0;
const OWNER: usize = 1;
const THREAD: usize = 2;
struct Socket {
    place: AtomicUsize,
    data: AtomicBool,
    // Registrations, and whether the queue still holds an event.
    queues: Mutex<[Option<bool>; 3]>,
    // A subscription and its notification.
    waiter: Mutex<(bool, bool)>,
    notified: Condvar,
}
impl Socket {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            place: AtomicUsize::new(HERE),
            data: AtomicBool::new(false),
            queues: Mutex::new([Some(false), None, None]),
            waiter: Mutex::new((false, false)),
            notified: Condvar::new(),
        })
    }
    fn notify(&self) {
        let mut waiter = self.waiter.lock().unwrap();
        if waiter.0 {
            waiter.1 = true;
            self.notified.notify_all();
        }
    }
    /// Adding reports readiness that already exists.
    fn insert(&self, queue: usize) {
        let mut queues = self.queues.lock().unwrap();
        queues[queue] = Some(self.data.load(Ordering::SeqCst));
    }
    fn remove(&self, queue: usize) {
        self.queues.lock().unwrap()[queue] = None;
    }
    fn arrive(&self) {
        let mut queues = self.queues.lock().unwrap();
        self.data.store(true, Ordering::SeqCst);
        for queue in queues.iter_mut().flatten() {
            *queue = true;
        }
        drop(queues);
        self.serve(HERE);
        self.serve(THREAD);
    }
    /// Take an event as the thread that polls this queue.
    fn serve(&self, queue: usize) {
        let taken = {
            let mut queues = self.queues.lock().unwrap();
            queues[queue].as_mut().is_some_and(std::mem::take)
        };
        if taken {
            self.notify();
        }
    }
    fn relocate(&self, to: usize) {
        self.insert(to);
        let from = self.place.swap(to, Ordering::SeqCst);
        self.remove(from);
    }
}

/// Wait for the data from a thread whose own queue is HERE.
fn read(socket: &Socket) {
    let mut subscribed = false;
    while !socket.data.load(Ordering::SeqCst) {
        if !subscribed {
            *socket.waiter.lock().unwrap() = (true, false);
            subscribed = true;
            // The production order: subscribe, check, try again.
            if socket.place.load(Ordering::SeqCst) == OWNER {
                socket.relocate(THREAD);
                socket.serve(THREAD);
            }
            continue;
        }
        let mut waiter = socket.waiter.lock().unwrap();
        while !waiter.1 {
            waiter = socket.notified.wait(waiter).unwrap();
        }
        *waiter = (false, false);
        subscribed = false;
    }
}

// The owner moves the socket to itself while another thread subscribes and
// data arrives. Then it stops at once, or stays and serves its queue.
fn moved_socket(stays: bool) {
    bounded(move || {
        let socket = Socket::new();
        let peer = {
            let socket = socket.clone();
            thread::spawn(move || socket.arrive())
        };
        let owner = {
            let socket = socket.clone();
            thread::spawn(move || {
                socket.relocate(OWNER);
                if stays {
                    peer.join().unwrap();
                    socket.serve(OWNER);
                } else {
                    socket.notify();
                    peer.join().unwrap();
                }
            })
        };
        read(&socket);
        owner.join().unwrap();
    });
}

#[test]
fn a_waiter_survives_a_move_to_an_owner_that_leaves() {
    moved_socket(false);
}

#[test]
fn a_waiter_survives_a_move_to_an_owner_that_stays() {
    moved_socket(true);
}
