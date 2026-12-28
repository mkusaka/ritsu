//! Edge-triggered kqueue.
use super::Event;
use rustix::{
    buffer::{spare_capacity, Buffer as Memory},
    event::kqueue::{
        self, EventFilter as Filter, EventFlags as Flags, UserDefinedFlags, UserFlags,
    },
};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, OwnedFd},
    time::{Duration, Instant},
};

pub struct Queue(OwnedFd);

/// Memory for the raw events of one thread.
pub type Buffer = Vec<kqueue::Event>;

#[allow(unsafe_code)]
fn kevent<B: Memory<kqueue::Event>>(
    queue: &OwnedFd,
    changes: &[kqueue::Event],
    events: B,
    limit: Option<Duration>,
) -> rustix::io::Result<B::Output> {
    // SAFETY: the kernel removes a filter when its descriptor is closed. A key is a
    // number that is never dereferenced, and a stale one is refused by the table.
    unsafe { kqueue::kevent(queue, changes, events, limit) }
}

fn data(key: u64) -> *mut std::ffi::c_void {
    std::ptr::without_provenance_mut(key as usize)
}

impl Queue {
    // Only the lookout observes children. Level triggering covers full batches.
    pub fn observe(&self, child: &Self, key: u64, add: bool) {
        let flags = if add { Flags::ADD } else { Flags::DELETE };
        let event = kqueue::Event::new(Filter::Read(child.0.as_raw_fd()), flags, data(key));
        kevent(&self.0, &[event], &mut [] as &mut [kqueue::Event], None).expect("observe kqueue");
    }

    pub fn new() -> io::Result<Self> {
        let queue = kqueue::kqueue()?;
        rustix::io::fcntl_setfd(&queue, rustix::io::FdFlags::CLOEXEC)?;
        let bell = Self::bell(UserFlags::empty(), Flags::ADD | Flags::CLEAR);
        kevent(&queue, &[bell], &mut [] as &mut [kqueue::Event], None)?;
        Ok(Self(queue))
    }

    fn bell(trigger: UserFlags, flags: Flags) -> kqueue::Event {
        let filter = Filter::User {
            ident: 0,
            flags: trigger,
            user_flags: UserDefinedFlags::new(0),
        };
        kqueue::Event::new(filter, flags, data(0))
    }

    /// Room for the events that one wait can return.
    pub fn buffer(events: usize) -> Buffer {
        Vec::with_capacity(events)
    }

    /// Report the edges of a source, starting with its present state. The source leaves
    /// the queue when its descriptor is closed.
    pub fn add(&self, source: &impl AsFd, key: u64) -> io::Result<()> {
        let fd = source.as_fd().as_raw_fd();
        let flags = Flags::ADD | Flags::CLEAR;
        let changes = [Filter::Read(fd), Filter::Write(fd)]
            .map(|filter| kqueue::Event::new(filter, flags, data(key)));
        kevent(&self.0, &changes, &mut [] as &mut [kqueue::Event], None)?;
        Ok(())
    }

    /// Forget a source whose descriptor stays open. Any error means that it is not there any
    /// more.
    pub fn delete(&self, source: &impl AsFd) {
        let fd = source.as_fd().as_raw_fd();
        // With receipts one change is made even if the other one fails.
        let flags = Flags::DELETE | Flags::RECEIPT;
        let changes = [Filter::Read(fd), Filter::Write(fd)]
            .map(|filter| kqueue::Event::new(filter, flags, data(0)));
        let mut receipts = Vec::with_capacity(changes.len());
        let _ = kevent(&self.0, &changes, spare_capacity(&mut receipts), None);
    }

    /// See the version for epoll. A kqueue has timers that any thread can move, but they
    /// ended about 4 ms late in a test in which the timeout of kevent ended 1 ms late.
    pub fn set_alarm(&self, _: impl FnOnce() -> Option<Instant>) -> bool {
        false
    }

    /// Wait for events, a call of `notify`, the first timer or the limit. `look` does not
    /// wait.
    pub fn wait(
        &self,
        raw: &mut Buffer,
        events: &mut Vec<Event>,
        look: bool,
        first: impl FnOnce() -> Option<Instant>,
        limit: Option<Instant>,
    ) {
        raw.clear();
        let limit = super::limit(look, first().into_iter().chain(limit).min());
        super::waited(kevent(&self.0, &[], spare_capacity(raw), limit));
        events.extend(raw.iter().filter_map(translate));
    }

    /// Make one present or future `wait` return.
    pub fn notify(&self) {
        let event = Self::bell(UserFlags::TRIGGER, Flags::empty());
        let _ = kevent(&self.0, &[event], &mut [] as &mut [kqueue::Event], None);
    }
}

/// None for the bell.
fn translate(event: &kqueue::Event) -> Option<Event> {
    let (readable, writable) = match event.filter() {
        Filter::Read(_) => (true, false),
        Filter::Write(_) => (false, true),
        _ => return None,
    };
    Some(Event {
        key: event.udata().addr() as u64,
        readable,
        writable,
        closed: event.flags().contains(Flags::EOF),
        // EV_OOBAND has the bit of EV_FLAG1.
        urgent: event.flags().bits() & 0x2000 != 0,
    })
}
