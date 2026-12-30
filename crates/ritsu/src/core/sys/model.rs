//! The event queue of a model: the simulated one in Shuttle, and only the
//! notification in Loom.
use super::Event;
use std::{io, time::Instant};

pub type Buffer = ();

#[cfg(ritsu_core_model = "shuttle")]
pub struct Queue {
    queue: ritsu_check::sim::Queue,
    /// With an alarm that any thread can move, as on Linux, or without, as on macOS.
    movable: bool,
    alarm: super::alarm::Alarm,
    state: super::sync::Mutex<State>,
}

/// The simulated queue has one notification and a deadline that is fixed when a wait
/// begins. So a new alarm ends the wait inside of `wait`, which then begins another one.
#[cfg(ritsu_core_model = "shuttle")]
#[derive(Default)]
struct State {
    /// `notify` was called.
    called: bool,
    /// When the timer goes off. Taken by the wait that sees it.
    rings: Option<Instant>,
    /// That changed, so the wait has a wrong deadline.
    moved: bool,
}

#[cfg(ritsu_core_model = "shuttle")]
impl Queue {
    pub fn new() -> io::Result<Self> {
        use shuttle::rand::Rng;
        Ok(Self {
            queue: ritsu_check::sim::Queue::new(),
            movable: shuttle::rand::thread_rng().gen(),
            alarm: Default::default(),
            state: Default::default(),
        })
    }
    pub fn buffer(_: usize) -> Buffer {}
    pub fn add(&self, source: &ritsu_check::sim::Socket, key: u64) -> io::Result<()> {
        self.queue.add(source, key);
        Ok(())
    }
    pub fn delete(&self, source: &ritsu_check::sim::Socket) {
        self.queue.remove(source);
    }
    pub fn set_alarm(&self, first: impl Fn() -> Option<Instant>) -> bool {
        if self.movable {
            self.alarm.update(&first, |due, _| {
                let mut state = self.state.lock().unwrap();
                (state.rings, state.moved) = (Some(due), true);
                drop(state);
                self.queue.notify();
            });
        }
        self.movable
    }
    pub fn wait(
        &self,
        _: &mut Buffer,
        events: &mut Vec<Event>,
        look: bool,
        first: impl Fn() -> Option<Instant>,
        limit: Option<Instant>,
    ) {
        let limit = if look {
            Some(super::time::now())
        } else if self.set_alarm(&first) {
            limit
        } else {
            first().into_iter().chain(limit).min()
        };
        let mut raw = Vec::new();
        loop {
            let rings = self.state.lock().unwrap().rings;
            self.queue
                .wait(&mut raw, limit.into_iter().chain(rings).min());
            let mut state = self.state.lock().unwrap();
            let now = super::time::now();
            let called = std::mem::take(&mut state.called);
            let moved = std::mem::take(&mut state.moved);
            let rang = state.rings.is_some_and(|at| at <= now);
            if rang {
                state.rings = None;
            }
            let over = limit.is_some_and(|limit| limit <= now);
            // Without a reason the wait is over as well, as the world may decide.
            if called || rang || over || !raw.is_empty() || !moved {
                break;
            }
        }
        events.extend(raw.into_iter().map(|event| Event {
            key: event.key,
            readable: event.readable,
            writable: event.writable,
            closed: event.closed,
            urgent: false,
        }));
    }
    pub fn notify(&self) {
        self.state.lock().unwrap().called = true;
        self.queue.notify();
    }
}

#[cfg(ritsu_core_model = "loom")]
#[derive(Default)]
pub struct Queue(super::sync::Mutex<bool>, super::sync::Condvar);
#[cfg(ritsu_core_model = "loom")]
impl Queue {
    pub fn new() -> io::Result<Self> {
        Ok(Self::default())
    }
    pub fn buffer(_: usize) -> Buffer {}
    pub fn add<T>(&self, _: &T, _: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn set_alarm(&self, _: impl Fn() -> Option<Instant>) -> bool {
        false
    }
    pub fn wait(
        &self,
        _: &mut Buffer,
        _: &mut Vec<Event>,
        look: bool,
        _: impl Fn() -> Option<Instant>,
        _: Option<Instant>,
    ) {
        let mut called = self.0.lock().unwrap();
        while !*called && !look {
            called = self.1.wait(called).unwrap();
        }
        *called = false;
    }
    pub fn notify(&self) {
        *self.0.lock().unwrap() = true;
        self.1.notify_one();
    }
}
