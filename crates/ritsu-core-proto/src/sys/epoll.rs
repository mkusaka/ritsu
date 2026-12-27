//! Edge-triggered epoll.
use super::Event;
use rustix::{
    buffer::spare_capacity,
    event::{
        epoll::{self, EventData, EventFlags},
        eventfd, EventfdFlags, Timespec,
    },
};
use std::{
    io,
    os::fd::{AsFd, OwnedFd},
    time::Instant,
};

const NOTIFY: u64 = u64::MAX;
pub struct Queue {
    epoll: OwnedFd,
    /// Written to and never read. Each write is an edge.
    bell: OwnedFd,
}

/// Memory for the raw events of one thread.
pub type Buffer = Vec<epoll::Event>;

impl Queue {
    pub fn new() -> io::Result<Self> {
        let epoll = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        let bell = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
        let flags = EventFlags::IN | EventFlags::ET;
        epoll::add(&epoll, &bell, EventData::new_u64(NOTIFY), flags)?;
        Ok(Self { epoll, bell })
    }

    /// Room for the events that one wait can return.
    pub fn buffer(events: usize) -> Buffer {
        Vec::with_capacity(events)
    }

    /// Report the edges of a source, starting with its present state. The source leaves
    /// the queue when its descriptor is closed.
    pub fn add(&self, source: &impl AsFd, key: u64) -> io::Result<()> {
        let flags =
            EventFlags::IN | EventFlags::OUT | EventFlags::PRI | EventFlags::RDHUP | EventFlags::ET;
        epoll::add(&self.epoll, source, EventData::new_u64(key), flags)?;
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
        // epoll_wait rounds up to a millisecond.
        let limit = super::limit(look, deadline);
        let limit = limit.map(|limit| Timespec::try_from(limit).expect("at most a day"));
        raw.clear();
        super::waited(epoll::wait(
            &self.epoll,
            spare_capacity(raw),
            limit.as_ref(),
        ));
        events.extend(raw.iter().filter_map(translate));
    }

    /// Make one present or future `wait` return.
    pub fn notify(&self) {
        // Full after 2^64 calls. Then there is an edge that nobody has taken.
        let _ = rustix::io::write(&self.bell, &1u64.to_ne_bytes());
    }
}

/// None for the bell.
fn translate(event: &epoll::Event) -> Option<Event> {
    let (key, flags) = (event.data.u64(), event.flags);
    let ended = flags.intersects(EventFlags::RDHUP | EventFlags::HUP | EventFlags::ERR);
    let failed = flags.intersects(EventFlags::HUP | EventFlags::ERR);
    (key != NOTIFY).then_some(Event {
        key,
        readable: ended || flags.intersects(EventFlags::IN | EventFlags::PRI),
        writable: failed || flags.contains(EventFlags::OUT),
        closed: ended,
        urgent: flags.contains(EventFlags::PRI),
    })
}
