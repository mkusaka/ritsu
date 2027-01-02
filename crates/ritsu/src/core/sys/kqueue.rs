//! Edge-triggered kqueue.
use super::Event;
use rustix::{
    buffer::{spare_capacity, Buffer as Memory},
    event::kqueue::{
        self, EventFilter as Filter, EventFlags as Flags, UserDefinedFlags, UserFlags,
    },
};
use std::{
    collections::HashMap,
    io,
    os::fd::{AsFd, AsRawFd, OwnedFd, RawFd},
    sync::Mutex,
    time::{Duration, Instant},
};

// EV_ADD replaces an existing filter's key rather than reporting EEXIST.
pub struct Queue(OwnedFd, Mutex<HashMap<RawFd, u64>>);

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
        Ok(Self(queue, Mutex::default()))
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
        let mut owners = self.1.lock().unwrap();
        if let Some(&old) = owners.get(&fd) {
            // Private sources close without deleting. Probe with the original key
            // so only a number whose filters are both gone can be reused.
            let missing = i64::from(rustix::io::Errno::NOENT.raw_os_error());
            if self.change(fd, Flags::ENABLE, old)? != [missing; 2] {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            owners.remove(&fd);
        }
        let flags = Flags::ADD | Flags::CLEAR;
        let changes = [Filter::Read(fd), Filter::Write(fd)]
            .map(|filter| kqueue::Event::new(filter, flags, data(key)));
        if let Err(error) = kevent(&self.0, &changes, &mut [] as &mut [kqueue::Event], None) {
            // The first filter may already be installed.
            let _ = self.change(fd, Flags::DELETE, key);
            return Err(error.into());
        }
        owners.insert(fd, key);
        Ok(())
    }

    /// Forget a source whose descriptor stays open. Any error means that it is not there any
    /// more.
    pub fn delete(&self, source: &impl AsFd) {
        let fd = source.as_fd().as_raw_fd();
        let mut owners = self.1.lock().unwrap();
        let _ = self.change(fd, Flags::DELETE, 0);
        owners.remove(&fd);
    }

    fn change(&self, fd: RawFd, flags: Flags, key: u64) -> rustix::io::Result<[i64; 2]> {
        let changes = [Filter::Read(fd), Filter::Write(fd)]
            .map(|filter| kqueue::Event::new(filter, flags | Flags::RECEIPT, data(key)));
        rustix::io::retry_on_intr(|| {
            let mut receipts = [std::mem::MaybeUninit::<kqueue::Event>::uninit(); 2];
            match kevent(&self.0, &changes, &mut receipts, Some(Duration::ZERO))?.0 {
                [read, write] => Ok([read.data(), write.data()]),
                _ => Err(rustix::io::Errno::IO),
            }
        })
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

#[test]
fn close_without_delete_releases_the_number() {
    use std::os::unix::net::UnixStream;
    let queue = Queue::new().unwrap();
    let (first, _peer) = UnixStream::pair().unwrap();
    let mut slot = OwnedFd::from(first);
    queue.add(&slot, 1).unwrap();
    let (next, _other) = UnixStream::pair().unwrap();
    rustix::io::dup2(&next, &mut slot).unwrap();
    queue.add(&slot, 2).unwrap();
}

#[test]
fn delete_releases_both_filters_while_the_descriptor_stays_open() {
    use std::os::unix::net::UnixStream;
    let queue = Queue::new().unwrap();
    let (source, _peer) = UnixStream::pair().unwrap();
    queue.add(&source, 1).unwrap();
    assert_eq!(
        queue.add(&source, 2).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    queue.delete(&source);
    queue.add(&source, 2).unwrap();
    let (mut raw, mut events) = (Queue::buffer(8), Vec::new());
    queue.wait(&mut raw, &mut events, true, || None, None);
    assert!(events.iter().any(|event| event.key == 2 && event.writable));
    assert!(events.iter().all(|event| event.key != 1));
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
