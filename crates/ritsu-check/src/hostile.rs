//! Code of the user that stops, wherever a scheduler calls it.
//!
//! Polls, destructors and wakers belong to the user, and each can block. A scheduler that calls
//! one of them while others still wait for what it has in its hands leaves them waiting too.
//! That is not seen by programs whose wakers only set a flag. So a program puts this code into
//! some places beside tasks that never stop, and states what must happen all the same.
//!
//! A waker can stop when it is called or when it is destroyed. One that stops in `clone` needs
//! unsafe code, so that is not covered.
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
    task::{Wake, Waker},
    time::Duration,
};

/// What code of the user does when it is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// It returns when the gate is open.
    Stops,
    /// It takes this many turns of other threads, or this many times 100 microseconds.
    Slow(usize),
}

/// When a waker or a value does that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// A waker that is called.
    Called,
    /// The last reference is dropped.
    Dropped,
}

trait Door: Send + Sync {
    fn pass(&self);
    fn open(&self);
    fn pause(&self);
    /// The name of the current thread.
    fn thread(&self) -> String;
}

macro_rules! door {
    ($name:ident, $library:ident, $pause:expr) => {
        struct $name($library::sync::Mutex<bool>, $library::sync::Condvar);
        impl $name {
            fn closed() -> Arc<dyn Door> {
                Arc::new(Self(
                    $library::sync::Mutex::new(false),
                    $library::sync::Condvar::new(),
                ))
            }
        }
        impl Door for $name {
            fn pass(&self) {
                let mut open = self.0.lock().unwrap();
                while !*open {
                    open = self.1.wait(open).unwrap();
                }
            }
            fn open(&self) {
                *self.0.lock().unwrap() = true;
                self.1.notify_all();
            }
            fn pause(&self) {
                $pause
            }
            fn thread(&self) -> String {
                String::from(
                    $library::thread::current()
                        .name()
                        .unwrap_or("without a name"),
                )
            }
        }
    };
}
door!(Real, std, std::thread::sleep(Duration::from_micros(100)));
door!(Simulated, shuttle, shuttle::thread::yield_now());

/// Holds up all code that it is given to. Clones share it.
#[derive(Clone)]
pub struct Gate {
    door: Arc<dyn Door>,
    // How often it was reached.
    reached: Arc<AtomicUsize>,
    // The threads that are in it. No engine switches under this lock.
    inside: Arc<Mutex<Vec<String>>>,
}

impl Gate {
    fn with(door: Arc<dyn Door>) -> Self {
        Self {
            door,
            reached: Arc::default(),
            inside: Arc::default(),
        }
    }

    /// For threads of the system.
    pub fn threads() -> Self {
        Self::with(Real::closed())
    }

    /// For threads of Shuttle, as in `simulate!`.
    pub fn simulated() -> Self {
        Self::with(Simulated::closed())
    }

    /// Whoever has stopped goes on, and nobody stops any more.
    pub fn open(&self) {
        self.door.open();
    }

    /// Stop here, for example in a poll.
    pub fn pass(&self, pace: Pace) {
        self.reached.fetch_add(1, SeqCst);
        let thread = self.door.thread();
        self.inside.lock().unwrap().push(thread.clone());
        match pace {
            Pace::Stops => self.door.pass(),
            Pace::Slow(turns) => (0..turns).for_each(|_| self.door.pause()),
        }
        let mut inside = self.inside.lock().unwrap();
        let place = inside.iter().position(|one| *one == thread);
        inside.swap_remove(place.expect("it is inside"));
    }

    /// How often code has come here.
    pub fn reached(&self) -> usize {
        self.reached.load(SeqCst)
    }

    /// The names of the threads that are in code that has stopped or is slow.
    pub fn inside(&self) -> Vec<String> {
        self.inside.lock().unwrap().clone()
    }

    /// A waker that stops when it is called or when its last clone is dropped.
    pub fn waker(&self, when: When, pace: Pace) -> Waker {
        match when {
            When::Called => Waker::from(Arc::new(StopsInWake(self.clone(), pace))),
            When::Dropped => Waker::from(Arc::new(StopsInDrop(self.clone(), pace))),
        }
    }

    /// A value whose destructor stops.
    pub fn guard(&self, pace: Pace) -> impl Send + Sync + 'static {
        StopsInDrop(self.clone(), pace)
    }
}

struct StopsInWake(Gate, Pace);
impl Wake for StopsInWake {
    fn wake(self: Arc<Self>) {
        self.0.pass(self.1);
    }
}

struct StopsInDrop(Gate, Pace);
impl Drop for StopsInDrop {
    fn drop(&mut self) {
        self.0.pass(self.1);
    }
}
impl Wake for StopsInDrop {
    fn wake(self: Arc<Self>) {
        drop(self);
    }
}
