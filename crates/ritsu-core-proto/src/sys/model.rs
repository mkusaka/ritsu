//! The event queue of a model: the simulated one in Shuttle, and only the
//! notification in Loom.
use super::Event;
use std::{io, time::Instant};

pub type Buffer = ();

#[cfg(ritsu_model = "shuttle")]
pub struct Queue(ritsu_check::sim::Queue);
#[cfg(ritsu_model = "shuttle")]
impl Queue {
    pub fn new() -> io::Result<Self> {
        Ok(Self(ritsu_check::sim::Queue::new()))
    }
    pub fn buffer(_: usize) -> Buffer {}
    pub fn add(&self, source: &ritsu_check::sim::Socket, key: u64) -> io::Result<()> {
        self.0.add(source, key);
        Ok(())
    }
    pub fn wait(
        &self,
        _: &mut Buffer,
        events: &mut Vec<Event>,
        look: bool,
        deadline: Option<Instant>,
    ) {
        let mut raw = Vec::new();
        let deadline = if look {
            Some(super::time::now())
        } else {
            deadline
        };
        self.0.wait(&mut raw, deadline);
        events.extend(raw.into_iter().map(|event| Event {
            key: event.key,
            readable: event.readable,
            writable: event.writable,
            closed: event.closed,
            urgent: false,
        }));
    }
    pub fn notify(&self) {
        self.0.notify();
    }
}

#[cfg(ritsu_model = "loom")]
#[derive(Default)]
pub struct Queue(super::sync::Mutex<bool>, super::sync::Condvar);
#[cfg(ritsu_model = "loom")]
impl Queue {
    pub fn new() -> io::Result<Self> {
        Ok(Self::default())
    }
    pub fn buffer(_: usize) -> Buffer {}
    pub fn add<T>(&self, _: &T, _: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn wait(&self, _: &mut Buffer, _: &mut Vec<Event>, look: bool, _: Option<Instant>) {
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
