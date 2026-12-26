//! Edge-triggered macOS readiness. Each descriptor is registered once, so
//! an event costs the same however many idle descriptors share the queue.
//! The table never owns a user descriptor.
use super::readiness::{
    directions, is_stop, lookup, may_stop, next_token, publish, reserve_fd, retire_filter, Interest,
};
use rustix::{
    buffer::{spare_capacity, Buffer},
    event::{
        kqueue::{self, Event, EventFilter as Filter, EventFlags as Flags},
        poll, PollFd, PollFlags, Timespec,
    },
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    io::{fcntl_setfd, Errno, FdFlags},
    net::{self, AddressFamily, SocketType},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    mem::MaybeUninit,
    net::{SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd, RawFd},
        unix::net::{SocketAddr as LocalAddr, UnixListener, UnixStream},
    },
    path::Path,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

#[derive(Default)]
struct Table {
    high: u64,
    live: HashMap<u64, Weak<Interest>>,
    // kqueue identifies a filter by descriptor number. Adding one twice
    // would silently redirect the first owner's events to the second.
    descriptors: HashSet<RawFd>,
    // The registration behind each reserved number.
    owners: HashMap<RawFd, u64>,
}
impl Table {
    /// Forget the owner of a number if that descriptor has been closed. An
    /// Async leaked with a borrowed descriptor never deregisters itself.
    /// Closing removes the kernel's filters, so an owner with none left can
    /// receive no event. The caller holds the number's new descriptor open.
    fn evict_closed(&mut self, queue: &OwnedFd, fd: RawFd) {
        let Some(&token) = self.owners.get(&fd) else {
            return;
        };
        // Enabling an enabled filter with its own token changes nothing. A
        // pipe can lack one direction, so require that both are missing.
        let missing = i64::from(Errno::NOENT.raw_os_error());
        if matches!(change(queue, fd, Flags::ENABLE, token), Ok(codes) if codes == [missing; 2]) {
            self.live.remove(&token);
            self.descriptors.remove(&fd);
            self.owners.remove(&fd);
        }
    }
}
struct Reactor {
    queue: OwnedFd,
    table: Mutex<Table>,
    failure: OnceLock<Errno>,
}
struct Running {
    reactor: Arc<Reactor>,
    worker: std::thread::JoinHandle<()>,
}
static REACTOR: Mutex<Option<Running>> = Mutex::new(None);

#[allow(unsafe_code)]
fn kevent<B: Buffer<Event>>(
    queue: &OwnedFd,
    changes: &[Event],
    events: B,
    limit: Option<Duration>,
) -> rustix::io::Result<B::Output> {
    // SAFETY: every descriptor filter belongs to an Async, which deletes it
    // before releasing the descriptor. If the owner closes it earlier, the
    // kernel removes the filter. User data is an integer, never dereferenced.
    unsafe { kqueue::kevent(queue, changes, events, limit) }
}

fn token_data(token: u64) -> *mut std::ffi::c_void {
    std::ptr::without_provenance_mut(token as usize)
}

/// Apply the same change to both directions and return each outcome. With
/// RECEIPT one failure does not hide the other or consume pending events.
fn change(queue: &OwnedFd, fd: RawFd, flags: Flags, token: u64) -> rustix::io::Result<[i64; 2]> {
    let data = token_data(token);
    let changes = [Filter::Read(fd), Filter::Write(fd)]
        .map(|filter| Event::new(filter, flags | Flags::RECEIPT, data));
    loop {
        let mut receipts = [MaybeUninit::<Event>::uninit(); 2];
        match kevent(queue, &changes, &mut receipts, Some(Duration::ZERO)) {
            // Both changes are idempotent.
            Err(Errno::INTR) => continue,
            Err(e) => return Err(e),
            Ok((receipts, _)) => {
                return match receipts {
                    [read, write] => Ok([read.data(), write.data()]),
                    _ => Err(Errno::IO),
                };
            }
        }
    }
}

/// Stop the shared macOS readiness thread if no client holds it. A
/// concurrent registration can start a successor before this returns.
/// Returns false if it is busy, absent or called from the driver itself.
pub fn shutdown_idle_reactor() -> io::Result<bool> {
    let running = {
        let mut shared = REACTOR.lock().unwrap();
        let Some(current) = shared.as_ref() else {
            return Ok(false);
        };
        let reactor = &current.reactor;
        // The registry and live thread each own a strong reference.
        // New clients must pass through this lock before registration.
        if !may_stop(
            Arc::strong_count(reactor),
            current.worker.thread().id() == std::thread::current().id(),
            reactor.failure.get().is_some(),
        ) {
            return Ok(false);
        }
        reactor.stop()?;
        shared.take().unwrap()
    };
    running
        .worker
        .join()
        .map_err(|_| io::Error::other("kqueue worker panicked"))?;
    Ok(true)
}

impl Reactor {
    fn get() -> io::Result<Arc<Self>> {
        let mut shared = REACTOR.lock().unwrap();
        if let Some(Running { reactor, .. }) = shared.as_ref() {
            if reactor.failure.get().is_none() {
                return Ok(reactor.clone());
            }
        }
        let reactor = Self::create()?;
        let worker = reactor.clone();
        let worker = std::thread::Builder::new()
            .name("ritsu-kqueue".into())
            .spawn(move || worker.run())?;
        *shared = Some(Running {
            reactor: reactor.clone(),
            worker,
        });
        Ok(reactor)
    }
    fn create() -> io::Result<Arc<Self>> {
        let queue = kqueue::kqueue()?;
        fcntl_setfd(&queue, FdFlags::CLOEXEC)?;
        Ok(Arc::new(Self {
            queue,
            table: Mutex::default(),
            failure: OnceLock::new(),
        }))
    }
    /// Token zero is reserved for this user event.
    fn stop(&self) -> io::Result<()> {
        let event = |flags, action| {
            let filter = Filter::User {
                ident: 0,
                flags: action,
                user_flags: kqueue::UserDefinedFlags::new(0),
            };
            Event::new(filter, flags, token_data(0))
        };
        let changes = [
            event(Flags::ADD | Flags::CLEAR, kqueue::UserFlags::NOINPUT),
            event(Flags::empty(), kqueue::UserFlags::TRIGGER),
        ];
        let mut none: [Event; 0] = [];
        loop {
            match kevent(&self.queue, &changes, &mut none, Some(Duration::ZERO)) {
                Err(Errno::INTR) => continue,
                result => return result.map(drop).map_err(Into::into),
            }
        }
    }
    fn fail(&self, error: Errno) {
        let live = {
            let mut table = self.table.lock().unwrap();
            // Commit terminal failure under the same lock as registration.
            if self.failure.set(error).is_err() {
                return;
            }
            std::mem::take(&mut table.live)
        };
        for interest in live.into_values().filter_map(|entry| entry.upgrade()) {
            interest.readers.notify_guarded();
            interest.writers.notify_guarded();
        }
    }
    fn run(&self) {
        let mut events = Vec::with_capacity(256);
        loop {
            match kevent(&self.queue, &[], spare_capacity(&mut events), None) {
                Ok(_) => (),
                Err(Errno::INTR) => continue,
                Err(e) => return self.fail(e),
            }
            for event in events.drain(..) {
                let id = event.udata().addr() as u64;
                if is_stop(id) {
                    return;
                }
                let Some(interest) =
                    lookup(&self.table.lock().unwrap().live, id).and_then(Weak::upgrade)
                else {
                    continue;
                };
                let filter = event.filter();
                let (read, write) = directions(
                    matches!(filter, Filter::Read(_)),
                    matches!(filter, Filter::Write(_)),
                    event.flags().intersects(Flags::EOF | Flags::ERROR),
                );
                if read {
                    interest.readers.notify_guarded();
                }
                if write {
                    interest.writers.notify_guarded();
                }
            }
        }
    }
}

/// One registered nonblocking descriptor. Wrap only pollable resources.
/// A descriptor number can belong to one wrapper at a time. Another attempt
/// returns AlreadyExists. A wrapper leaked with a borrowed descriptor stops
/// counting once that descriptor is closed.
pub struct Async<T: AsFd> {
    // Present until into_inner or drop takes it.
    fd: Option<T>,
    raw: RawFd,
    reactor: Arc<Reactor>,
    token: u64,
    interest: Arc<Interest>,
}
impl<T: AsFd> Drop for Async<T> {
    fn drop(&mut self) {
        drop(self.deregister());
    }
}
impl<T: AsFd> Async<T> {
    /// Set nonblocking mode before registration. Do not concurrently
    /// change status flags through another alias of the open file.
    pub fn new(fd: T) -> io::Result<Self> {
        nonblocking(&fd)?;
        Self::register(fd, Reactor::get()?)
    }
    fn register(fd: T, reactor: Arc<Reactor>) -> io::Result<Self> {
        Self::register_with(fd, reactor, change)
    }

    fn register_with(
        fd: T,
        reactor: Arc<Reactor>,
        update: impl Fn(&OwnedFd, RawFd, Flags, u64) -> rustix::io::Result<[i64; 2]>,
    ) -> io::Result<Self> {
        let interest = Arc::new(Interest::default());
        let raw = fd.as_fd().as_raw_fd();
        let token = {
            let mut table = reactor.table.lock().unwrap();
            if let Some(error) = reactor.failure.get() {
                return Err((*error).into());
            }
            let token = next_token(table.high)
                .ok_or_else(|| io::Error::other("kqueue token exhaustion"))?;
            table.evict_closed(&reactor.queue, raw);
            if !reserve_fd(&mut table.descriptors, raw) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            table.high = token;
            let result = update(&reactor.queue, raw, Flags::ADD | Flags::CLEAR, token)
                .map_err(io::Error::from)
                .and_then(|codes| {
                    // A pipe without a peer can report EPIPE immediately.
                    let broken = i64::from(Errno::PIPE.raw_os_error());
                    match codes.into_iter().find(|&e| e != 0 && e != broken) {
                        Some(code) => Err(io::Error::from_raw_os_error(code as i32)),
                        None => Ok(()),
                    }
                });
            if let Err(error) = result {
                // Even a failed syscall can have applied one of the changes.
                let Table {
                    live, descriptors, ..
                } = &mut *table;
                retire_filter(live, descriptors, token, raw, |_, _, key, fd| {
                    let _ = update(&reactor.queue, fd, Flags::DELETE, key);
                });
                return Err(error);
            }
            publish(&mut table.live, token, Arc::downgrade(&interest));
            table.owners.insert(raw, token);
            token
        };
        Ok(Self {
            fd: Some(fd),
            raw,
            reactor,
            token,
            interest,
        })
    }
    fn deregister(&mut self) -> Option<T> {
        let fd = self.fd.take()?;
        // Keep the number reserved until its filters are gone.
        let mut table = self.reactor.table.lock().unwrap();
        if table.owners.get(&self.raw) != Some(&self.token) {
            return Some(fd); // evicted, and the number may have a new owner
        }
        table.owners.remove(&self.raw);
        let Table {
            live, descriptors, ..
        } = &mut *table;
        retire_filter(live, descriptors, self.token, self.raw, |_, _, key, raw| {
            let _ = change(&self.reactor.queue, raw, Flags::DELETE, key);
        });
        Some(fd)
    }

    /// Borrow the descriptor. Do not clear its nonblocking mode.
    pub fn get_ref(&self) -> &T {
        self.fd.as_ref().expect("descriptor taken")
    }

    /// Remove the registration and return the descriptor, which stays in
    /// nonblocking mode. Waits kept in a PollState receive no more events.
    pub fn into_inner(mut self) -> io::Result<T> {
        Ok(self.deregister().expect("descriptor taken"))
    }

    pub(super) fn interest(&self) -> &Interest {
        &self.interest
    }

    pub(super) fn failure(&self) -> &OnceLock<Errno> {
        &self.reactor.failure
    }
}
fn nonblocking(fd: &impl AsFd) -> io::Result<()> {
    let flags = fcntl_getfl(fd)?;
    if !flags.contains(OFlags::NONBLOCK) {
        fcntl_setfl(fd, flags | OFlags::NONBLOCK)?;
    }
    Ok(())
}
/// A nonblocking socket that is closed on exec. Writes to a closed peer
/// return BrokenPipe without SIGPIPE, as with sockets created by std.
pub(super) fn socket(domain: AddressFamily, kind: SocketType) -> io::Result<OwnedFd> {
    let fd = net::socket(domain, kind, None)?;
    fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
    net::sockopt::set_socket_nosigpipe(&fd, true)?;
    nonblocking(&fd)?;
    Ok(fd)
}
fn connect(domain: AddressFamily, addr: &impl net::addr::SocketAddrArg) -> io::Result<OwnedFd> {
    let fd = socket(domain, SocketType::STREAM)?;
    match net::connect(&fd, addr) {
        Ok(()) | Err(Errno::INPROGRESS) => Ok(fd),
        Err(e) => Err(e.into()),
    }
}
include!("socket_ops.rs");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalExecutor;
    use std::{
        future::Future,
        io::{Read, Write},
        sync::atomic::{AtomicUsize, Ordering},
        task::{Context, Poll, Wake, Waker},
    };
    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn blocked(_: &UnixStream) -> io::Result<()> {
        Err(io::ErrorKind::WouldBlock.into())
    }
    fn started() -> (Arc<Reactor>, std::thread::JoinHandle<()>) {
        let reactor = Reactor::create().unwrap();
        let worker = reactor.clone();
        (reactor, std::thread::spawn(move || worker.run()))
    }
    fn within<T>(future: impl Future<Output = T>) -> T {
        LocalExecutor::new()
            .run_until(crate::io::timeout(Duration::from_secs(10), future))
            .expect("readiness was lost")
    }

    #[test]
    fn one_event_wakes_only_its_descriptor_among_idle_peers() {
        let (reactor, worker) = started();
        let mut idle = Vec::new();
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        for _ in 0..32 {
            let (a, b) = UnixStream::pair().unwrap();
            idle.push((Async::register(a, reactor.clone()).unwrap(), b));
        }
        let mut waits: Vec<_> = idle.iter().map(|(a, _)| Box::pin(a.readable())).collect();
        for wait in &mut waits {
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        let (a, mut b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let a = Async::register(a, reactor.clone()).unwrap();
        // Repeated edges on one registration, each after a drained read.
        for n in 0..64u8 {
            within(async {
                let mut read = std::pin::pin!(a.read_with(|mut s| {
                    let mut byte = [0];
                    s.read_exact(&mut byte).map(|_| byte[0])
                }));
                assert!(
                    std::future::poll_fn(|cx| Poll::Ready(read.as_mut().poll(cx).is_pending()))
                        .await
                );
                b.write_all(&[n]).unwrap();
                assert_eq!(read.await.unwrap(), n);
            });
        }
        assert_eq!(count.0.load(Ordering::Relaxed), 0);
        // Peer closure is an event for every remaining waiter.
        drop(waits);
        for (a, b) in idle {
            drop(b);
            within(a.readable()).unwrap();
        }
        drop(a);
        reactor.stop().unwrap();
        worker.join().unwrap();
        assert_eq!(Arc::strong_count(&reactor), 1);
    }

    #[test]
    fn failed_change_rolls_back_before_a_borrowed_descriptor_is_reused() {
        let reactor = Reactor::create().unwrap();
        let (a, _b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        for syscall_error in [true, false] {
            let deletes = AtomicUsize::new(0);
            let result = Async::register_with(&a, reactor.clone(), |queue, raw, flags, token| {
                let codes = change(queue, raw, flags, token)?;
                if flags.contains(Flags::DELETE) {
                    deletes.fetch_add(1, Ordering::Relaxed);
                    return Ok(codes);
                }
                // The kernel accepted filters but user space lost receipts.
                if syscall_error {
                    Err(Errno::IO)
                } else {
                    Ok([0, i64::from(Errno::IO.raw_os_error())])
                }
            });
            assert!(result.is_err());
            assert_eq!(deletes.load(Ordering::Relaxed), 1);
            let table = reactor.table.lock().unwrap();
            assert!(table.live.is_empty() && table.descriptors.is_empty());
            let spent = table.high;
            drop(table);
            let retry = Async::register(&a, reactor.clone()).unwrap();
            assert!(retry.token > spent);
            drop(retry);
        }
    }

    #[test]
    fn duplicate_number_is_rejected_and_reusable_after_drop() {
        let (reactor, worker) = started();
        let (a, mut b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let first = Async::register(&a, reactor.clone()).unwrap();
        let error = Async::register(&a, reactor.clone()).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        // The rejected attempt must not redirect or delete the first filter.
        within(async {
            let mut ready = std::pin::pin!(first.readable());
            assert!(
                std::future::poll_fn(|cx| Poll::Ready(ready.as_mut().poll(cx).is_pending())).await
            );
            b.write_all(b"x").unwrap();
            ready.await.unwrap();
        });
        // Distinct duplicates of one socket have independent filters.
        let alias = Async::register(a.try_clone().unwrap(), reactor.clone()).unwrap();
        drop(first);
        within(alias.readable()).unwrap();
        let again = Async::register(&a, reactor.clone()).unwrap();
        within(again.readable()).unwrap();
        drop((alias, again));
        let table = reactor.table.lock().unwrap();
        assert!(table.live.is_empty() && table.descriptors.is_empty());
        drop(table);
        reactor.stop().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn a_forgotten_borrow_does_not_reserve_its_number_after_close() {
        let (reactor, worker) = started();
        let (a, _b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let raw = a.as_raw_fd();
        std::mem::forget(Async::register(&a, reactor.clone()).unwrap());
        // Still open, so the number is taken.
        let error = Async::register(&a, reactor.clone()).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        // Give the number to another socket. The old one closes with it.
        let (c, mut d) = UnixStream::pair().unwrap();
        c.set_nonblocking(true).unwrap();
        let mut slot = OwnedFd::from(a);
        rustix::io::dup2(&c, &mut slot).unwrap();
        assert_eq!(slot.as_raw_fd(), raw);
        let next = Async::register(UnixStream::from(slot), reactor.clone()).unwrap();
        within(async {
            let mut ready = std::pin::pin!(next.readable());
            assert!(
                std::future::poll_fn(|cx| Poll::Ready(ready.as_mut().poll(cx).is_pending())).await
            );
            d.write_all(b"x").unwrap();
            ready.await.unwrap();
        });
        drop(next);
        let table = reactor.table.lock().unwrap();
        assert!(table.live.is_empty() && table.descriptors.is_empty());
        drop(table);
        reactor.stop().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn full_writer_resumes_after_drain_and_peer_close() {
        let (reactor, worker) = started();
        let (a, mut b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let a = Async::register(a, reactor.clone()).unwrap();
        const TOTAL: usize = 1 << 20;
        let drain = std::thread::spawn(move || {
            let mut left = TOTAL;
            let mut bytes = [0; 4096];
            while left > 0 {
                left -= b.read(&mut bytes).unwrap();
            }
        });
        within(async {
            let mut left = TOTAL;
            while left > 0 {
                let size = left.min(4096);
                left -= a
                    .write_with(|mut s| s.write(&[1; 4096][..size]))
                    .await
                    .unwrap();
            }
        });
        drain.join().unwrap();
        // Fill the buffer again, then close the peer while a write waits.
        let (a, b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let a = Async::register(a, reactor.clone()).unwrap();
        while a.get_ref().write(&[1; 4096]).is_ok() {}
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(b);
        });
        assert!(within(a.write_with(|mut s| s.write(&[1]))).is_err());
        closer.join().unwrap();
        drop(a);
        reactor.stop().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn pipe_ends_accept_unsupported_or_broken_directions() {
        let (reactor, worker) = started();
        let (read, write) = io::pipe().unwrap();
        nonblocking(&read).unwrap();
        nonblocking(&write).unwrap();
        let input = Async::register(read, reactor.clone()).unwrap();
        let output = Async::register(write, reactor.clone()).unwrap();
        within(async {
            output
                .write_with(|fd| rustix::io::write(fd, b"p").map_err(Into::into))
                .await
                .unwrap();
            let mut byte = [0];
            input
                .read_with(|fd| rustix::io::read(fd, &mut byte).map_err(Into::into))
                .await
                .unwrap();
            assert_eq!(&byte, b"p");
        });
        drop(output);
        within(input.readable()).unwrap();
        drop(input);
        let (read, write) = io::pipe().unwrap();
        drop(read);
        nonblocking(&write).unwrap();
        let output = Async::register(write, reactor.clone()).unwrap();
        assert!(within(
            output.write_with(|fd| rustix::io::write(fd, b"p").map_err(io::Error::from))
        )
        .is_err());
        drop(output);
        // A regular failure must leave neither the number nor a filter.
        let closed = {
            let table = reactor.table.lock().unwrap();
            assert!(table.live.is_empty() && table.descriptors.is_empty());
            table.high
        };
        assert!(closed >= 3);
        reactor.stop().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn fatal_wait_detaches_both_directions_and_seals_registration() {
        let reactor = Reactor::create().unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        let fd = Async::register(a, reactor.clone()).unwrap();
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        let mut read = std::pin::pin!(fd.read_with(blocked));
        let mut write = std::pin::pin!(fd.write_with(blocked));
        assert!(read.as_mut().poll(&mut cx).is_pending());
        assert!(write.as_mut().poll(&mut cx).is_pending());
        reactor.fail(Errno::IO);
        reactor.fail(Errno::INVAL);
        assert_eq!(count.0.load(Ordering::Relaxed), 2);
        for result in [read.as_mut().poll(&mut cx), write.as_mut().poll(&mut cx)] {
            assert!(
                matches!(result, Poll::Ready(Err(e)) if e.raw_os_error()==Some(Errno::IO.raw_os_error()))
            );
        }
        assert!(Async::register(b, reactor).is_err());
    }
}
