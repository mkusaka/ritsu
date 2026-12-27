//! Edge-triggered kqueue.
use super::Event;
use rustix::{
    buffer::{spare_capacity, Buffer as Memory},
    event::kqueue::{
        self, EventFilter as Filter, EventFlags as Flags, UserDefinedFlags, UserFlags,
    },
    io::Errno,
};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, OwnedFd},
    time::{Duration, Instant},
};

const BATCH: usize = 128;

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

    pub fn buffer() -> Buffer {
        Vec::with_capacity(BATCH)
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

    /// Wait for events, a call of `notify` or the deadline. `look` does not wait.
    pub fn wait(
        &self,
        raw: &mut Buffer,
        events: &mut Vec<Event>,
        look: bool,
        deadline: Option<Instant>,
    ) {
        const DAY: Duration = Duration::from_secs(86_400);
        let limit = match deadline {
            _ if look => Some(Duration::ZERO),
            None => None,
            Some(due) => Some(due.saturating_duration_since(super::time::now()).min(DAY)),
        };
        raw.clear();
        match kevent(&self.0, &[], spare_capacity(raw), limit) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => panic!("kevent failed: {error}"),
        }
        events.extend(raw.iter().filter_map(|event| {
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
        }));
    }

    /// Make one present or future `wait` return.
    pub fn notify(&self) {
        let event = Self::bell(UserFlags::TRIGGER, Flags::empty());
        let _ = kevent(&self.0, &[event], &mut [] as &mut [kqueue::Event], None);
    }
}
