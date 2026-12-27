//! Edge-triggered Linux readiness. The table never owns a user descriptor.
use super::readiness::{
    detach, directions, is_stop, lookup, may_stop, next_token, publish, Interest,
};
use super::{
    parker::Occupancy,
    worker::{Home, Store, Watch},
};
use rustix::{
    buffer::spare_capacity,
    event::{
        epoll::{self, EventFlags as Flags},
        eventfd, poll, EventfdFlags, PollFd, PollFlags, Timespec,
    },
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    io::Errno,
    net::{self, AddressFamily, SocketFlags, SocketType},
    time::{
        timerfd_create, timerfd_settime, Itimerspec, TimerfdClockId, TimerfdFlags,
        TimerfdTimerFlags,
    },
};
use std::{
    collections::HashMap,
    io,
    net::{SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::net::{SocketAddr as LocalAddr, UnixListener, UnixStream},
    },
    path::Path,
    sync::{atomic::AtomicBool, Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Table {
    high: u64,
    live: HashMap<u64, Weak<Interest>>,
}
pub(super) type Events = Vec<epoll::Event>;
/// The token of a registration.
pub(super) type Key = u64;
pub(super) struct Reactor {
    epoll: OwnedFd,
    table: Mutex<Table>,
    failure: OnceLock<Errno>,
    // Only created for drivers and shutdown. Never read. See `interrupt`.
    signal: OnceLock<OwnedFd>,
    stopping: AtomicBool,
    pub(super) watch: Watch,
    occupancy: Occupancy,
    // Timers do not hold the queue, so they keep no descriptor open.
    pub(super) deadlines: Arc<Store>,
}
/// Ends the sleep of an owner at a deadline.
///
/// A timerfd has no slack. The kernel may delay the timeout of an epoll_wait
/// or epoll_pwait2 by a thousandth of its length, 100 us for 100 ms and never
/// less than 50 us by default.
pub(super) struct Alarm {
    timer: OwnedFd,
    // When it goes off next, unless that has passed.
    set: Option<Instant>,
}
impl Alarm {
    /// Uses token zero like `interrupt`, so a watchdog that takes the event
    /// hands it back to the owner.
    pub(super) fn new(queue: &Reactor) -> io::Result<Self> {
        let flags = TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK;
        let timer = timerfd_create(TimerfdClockId::Monotonic, flags)?;
        let data = epoll::EventData::new_u64(0);
        epoll::add(&queue.epoll, &timer, data, Flags::IN | Flags::ET)?;
        Ok(Self { timer, set: None })
    }
    /// An alarm that is set for an earlier time stays. The owner then wakes up
    /// early once, which costs less than a system call for every cancelled
    /// timer. Nobody reads the descriptor. Setting it again clears an old
    /// expiration, and every new one is a new edge.
    fn set(&mut self, due: Instant, now: Instant) -> rustix::io::Result<()> {
        if self.set.is_some_and(|at| at <= now) {
            self.set = None;
        }
        if self.set.is_some_and(|at| at <= due) {
            return Ok(());
        }
        // Not zero, which would switch it off.
        let left = due - now;
        let value = Itimerspec {
            it_interval: Timespec::default(),
            it_value: Timespec {
                tv_sec: left.as_secs() as _,
                tv_nsec: left.subsec_nanos() as _,
            },
        };
        timerfd_settime(&self.timer, TimerfdTimerFlags::empty(), &value)?;
        self.set = Some(due);
        Ok(())
    }
}
struct Running {
    reactor: Arc<Reactor>,
    worker: std::thread::JoinHandle<()>,
}
static REACTOR: Mutex<Option<Running>> = Mutex::new(None);

/// Stop the shared Linux readiness thread if no client holds it. A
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
        .map_err(|_| io::Error::other("epoll worker panicked"))?;
    Ok(true)
}

impl Reactor {
    pub(super) fn get() -> io::Result<Arc<Self>> {
        let mut shared = REACTOR.lock().unwrap();
        if let Some(Running { reactor, .. }) = shared.as_ref() {
            if reactor.failure.get().is_none() {
                return Ok(reactor.clone());
            }
        }
        let reactor = Self::create()?;
        let worker = reactor.clone();
        let worker = std::thread::Builder::new()
            .name("ritsu-epoll".into())
            .spawn(move || worker.run())?;
        *shared = Some(Running {
            reactor: reactor.clone(),
            worker,
        });
        Ok(reactor)
    }
    pub(super) fn create() -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            epoll: epoll::create(epoll::CreateFlags::CLOEXEC)?,
            table: Mutex::default(),
            failure: OnceLock::new(),
            signal: OnceLock::new(),
            stopping: AtomicBool::new(false),
            watch: Watch::default(),
            occupancy: Occupancy::new(),
            deadlines: Arc::new(Store::new()),
        }))
    }
    pub(super) fn stop(&self) -> io::Result<()> {
        self.enable_interrupt()?;
        super::readiness::publish_stop(&self.stopping);
        self.interrupt();
        Ok(())
    }
    pub(super) fn stopping(&self) -> bool {
        super::readiness::stop_requested(&self.stopping)
    }
    /// Install the eventfd behind `interrupt`. Safe to repeat. Token zero is
    /// reserved for it.
    pub(super) fn enable_interrupt(&self) -> io::Result<()> {
        if self.signal.get().is_none() {
            let signal = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
            let data = epoll::EventData::new_u64(0);
            epoll::add(&self.epoll, &signal, data, Flags::IN | Flags::ET)?;
            // Closing a second one after a race also removes it from epoll.
            let _ = self.signal.set(signal);
        }
        Ok(())
    }
    /// Make one wait return, now or in the future. Every write is a new edge,
    /// so nobody has to read the counter.
    pub(super) fn interrupt(&self) {
        let signal = self.signal.get().expect("interrupt not installed");
        loop {
            match rustix::io::write(signal, &1u64.to_ne_bytes()) {
                Ok(_) => return,
                Err(Errno::INTR) => (),
                // The counter is full after 2^64 writes. Reset it.
                Err(Errno::AGAIN) => {
                    let _ = rustix::io::read(signal, &mut [0; 8]);
                }
                Err(error) => panic!("cannot signal an eventfd: {error}"),
            }
        }
    }
    /// Whether a look can find nothing but an interrupt. Exact for the owner,
    /// except that it can miss that another thread removed the last one.
    pub(super) fn vacant(&self) -> bool {
        self.occupancy.vacant()
    }
    pub(super) fn failed(&self) -> bool {
        self.failure.get().is_some()
    }
    pub(super) fn fail(&self, error: Errno) {
        let live = {
            let mut table = self.table.lock().unwrap();
            // Commit terminal failure under the same lock as registration.
            if self.failure.set(error).is_err() {
                return;
            }
            std::mem::take(&mut table.live)
        };
        for interest in live.into_values().filter_map(|entry| entry.upgrade()) {
            interest.fail(error);
        }
    }
    /// Everything registered at one moment.
    pub(super) fn interests(&self) -> Vec<Arc<Interest>> {
        let table = self.table.lock().unwrap();
        table.live.values().filter_map(Weak::upgrade).collect()
    }
    /// Replace the contents of the buffer. A signal ends the wait early.
    pub(super) fn wait(
        &self,
        events: &mut Events,
        limit: Option<Duration>,
    ) -> rustix::io::Result<()> {
        events.clear();
        // Whole milliseconds, so that old kernels need no newer system call.
        // The caller's limits are short and never need to be exact.
        let limit = limit.map(|limit| Timespec {
            tv_sec: limit.as_secs() as _,
            tv_nsec: (limit.subsec_nanos().div_ceil(1_000_000).min(999) * 1_000_000) as _,
        });
        match epoll::wait(&self.epoll, spare_capacity(events), limit.as_ref()) {
            Ok(_) | Err(Errno::INTR) => Ok(()),
            Err(error) => Err(error),
        }
    }
    /// Owner only. Wait without a limit, but at most until a deadline. Can end
    /// early, never because the deadline was rounded.
    pub(super) fn sleep(
        &self,
        events: &mut Events,
        due: Option<Instant>,
        alarm: &mut Alarm,
    ) -> rustix::io::Result<()> {
        let mut limit = None;
        if let Some(due) = due {
            let now = Instant::now();
            if due <= now {
                limit = Some(Duration::ZERO);
            } else {
                alarm.set(due, now)?;
            }
        }
        self.wait(events, limit)
    }
    /// Notify the waits. Returns true if there was an interrupt.
    pub(super) fn dispatch(&self, events: &mut Events) -> bool {
        let mut interrupted = false;
        for event in events.drain(..) {
            let id = event.data.u64();
            if is_stop(id) {
                interrupted = true;
                continue;
            }
            let Some(interest) =
                lookup(&self.table.lock().unwrap().live, id).and_then(Weak::upgrade)
            else {
                continue;
            };
            let bits = event.flags;
            let (read, write) = directions(
                bits.intersects(Flags::IN | Flags::RDHUP),
                bits.contains(Flags::OUT),
                bits.intersects(Flags::ERR | Flags::HUP),
            );
            if read {
                interest.readers.notify_guarded();
            }
            if write {
                interest.writers.notify_guarded();
            }
        }
        interrupted
    }

    /// Takes a borrowed descriptor, so that a user's as_fd runs before this
    /// locks the table.
    pub(super) fn insert(&self, fd: BorrowedFd<'_>, interest: &Arc<Interest>) -> io::Result<Key> {
        let mut table = self.table.lock().unwrap();
        if let Some(error) = self.failure.get() {
            return Err((*error).into());
        }
        let token =
            next_token(table.high).ok_or_else(|| io::Error::other("epoll token exhaustion"))?;
        table.high = token;
        epoll::add(
            &self.epoll,
            fd,
            epoll::EventData::new_u64(token),
            Flags::ET | Flags::IN | Flags::OUT | Flags::RDHUP,
        )?;
        publish(&mut table.live, token, Arc::downgrade(interest));
        self.occupancy.set(table.live.len());
        Ok(token)
    }

    pub(super) fn remove(&self, fd: BorrowedFd<'_>, token: Key) {
        let mut table = self.table.lock().unwrap();
        detach(&mut table.live, token);
        self.occupancy.set(table.live.len());
        drop(table);
        let _ = epoll::delete(&self.epoll, fd);
    }
}

#[cfg(test)]
#[path = "parked.rs"]
mod parked;

/// One registered nonblocking descriptor. Wrap only pollable resources.
pub struct Async<T: AsFd> {
    // Present until into_inner or drop takes it.
    fd: Option<T>,
    home: Home,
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
        let flags = fcntl_getfl(&fd)?;
        if !flags.contains(OFlags::NONBLOCK) {
            fcntl_setfl(&fd, flags | OFlags::NONBLOCK)?;
        }
        let interest = Arc::new(Interest::default());
        let home = Home::nearest(fd.as_fd(), &interest)?;
        Ok(Self {
            fd: Some(fd),
            home,
            interest,
        })
    }
    #[cfg(test)]
    fn register(fd: T, reactor: Arc<Reactor>) -> io::Result<Self> {
        let interest = Arc::new(Interest::default());
        let key = reactor.insert(fd.as_fd(), &interest)?;
        Ok(Self {
            fd: Some(fd),
            home: Home::fixed(reactor, key),
            interest,
        })
    }

    fn deregister(&mut self) -> Option<T> {
        let fd = self.fd.take()?;
        self.home.remove(fd.as_fd());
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

    pub(super) fn shared_interest(&self) -> &Arc<Interest> {
        &self.interest
    }

    pub(super) fn home(&self) -> &Home {
        &self.home
    }
}
/// A nonblocking socket that is closed on exec.
pub(super) fn socket(domain: AddressFamily, kind: SocketType) -> io::Result<OwnedFd> {
    let flags = SocketFlags::NONBLOCK | SocketFlags::CLOEXEC;
    Ok(net::socket_with(domain, kind, flags, None)?)
}
/// Start a connection. True means that it is still in progress.
fn connect(
    domain: AddressFamily,
    addr: &impl net::addr::SocketAddrArg,
) -> io::Result<(OwnedFd, bool)> {
    let fd = socket(domain, SocketType::STREAM)?;
    match net::connect(&fd, addr) {
        Ok(()) => Ok((fd, false)),
        Err(Errno::INPROGRESS) => Ok((fd, true)),
        Err(e) => Err(e.into()),
    }
}
include!("socket_ops.rs");

#[cfg(test)]
#[path = "delayed.rs"]
mod delayed;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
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

    #[test]
    fn descriptor_callbacks_run_outside_the_table_lock() {
        struct Probe {
            stream: UnixStream,
            reactor: Arc<Reactor>,
            calls: std::rc::Rc<std::cell::Cell<usize>>,
        }
        impl AsFd for Probe {
            fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
                // Blocking here instead would deadlock on a held lock.
                assert!(self.reactor.table.try_lock().is_ok(), "table locked");
                self.calls.set(self.calls.get() + 1);
                self.stream.as_fd()
            }
        }
        let reactor = Reactor::create().unwrap();
        let calls = std::rc::Rc::default();
        let (stream, _peer) = UnixStream::pair().unwrap();
        let probe = Probe {
            stream,
            reactor: reactor.clone(),
            calls: std::rc::Rc::clone(&calls),
        };
        let registered = Async::register(probe, reactor.clone()).unwrap();
        assert_eq!(calls.get(), 1);
        drop(registered);
        assert_eq!(calls.get(), 2);
        assert!(reactor.table.lock().unwrap().live.is_empty());
    }

    #[test]
    fn repeated_immediate_edges_spend_the_poll_budget() {
        let reactor = Reactor::create().unwrap();
        let (a, _b) = UnixStream::pair().unwrap();
        let fd = Async::register(a, reactor).unwrap();
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        let attempts = std::cell::Cell::new(0u32);
        let limit = 2 * crate::coop::DEFAULT_BUDGET;
        let mut read = std::pin::pin!(fd.read_with(|s| {
            let n = attempts.get() + 1;
            attempts.set(n);
            if n > limit {
                return Ok(());
            }
            fd.interest.readers.notify_guarded();
            blocked(s)
        }));
        assert!(crate::coop::scoped(|| read.as_mut().poll(&mut cx)).is_pending());
        assert_eq!(attempts.get(), limit);
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert!(matches!(
            crate::coop::scoped(|| read.as_mut().poll(&mut cx)),
            Poll::Ready(Ok(()))
        ));
    }

    #[test]
    fn sparse_epoll_batch_delivers_every_live_callback_once() {
        use std::io::Write;

        struct Record(usize, Arc<Mutex<Vec<usize>>>);
        impl Wake for Record {
            fn wake(self: Arc<Self>) {
                self.1.lock().unwrap().push(self.0);
                if self.0 == 31 {
                    panic!("detached callback failed");
                }
            }
        }

        let reactor = Reactor::create().unwrap();
        let (stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let fd = Async::register(stream, reactor.clone()).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut readers = Vec::new();
        for i in 0..129 {
            let mut op = Box::pin(fd.read_with(blocked));
            for label in [i + 1000, i] {
                let waker = Waker::from(Arc::new(Record(label, log.clone())));
                let mut cx = Context::from_waker(&waker);
                assert!(op.as_mut().poll(&mut cx).is_pending());
            }
            readers.push(Some(op));
        }
        // Cancel after enrollment so later readers cannot refill the head.
        for i in (0..129).step_by(3) {
            readers[i] = None;
        }
        peer.write_all(&[1]).unwrap();
        let mut events = Events::with_capacity(4);
        reactor
            .wait(&mut events, Some(Duration::from_secs(1)))
            .unwrap();
        reactor.dispatch(&mut events);
        let expected: Vec<_> = (0..129).filter(|i| i % 3 != 0).collect();
        assert_eq!(*log.lock().unwrap(), expected);
        drop(readers);
        fd.interest.readers.notify_guarded();
        assert_eq!(*log.lock().unwrap(), expected);
    }

    #[test]
    fn stale_epoll_batch_cannot_wake_reregistered_readers() {
        use std::io::Write;

        let reactor = Reactor::create().unwrap();
        let (stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        peer.write_all(&[1]).unwrap();
        let original = Async::register(stream, reactor.clone()).unwrap();
        let held = original.shared_interest().clone();
        let mut events = Events::with_capacity(4);
        let timeout = Some(Duration::from_secs(1));
        reactor.wait(&mut events, timeout).unwrap();
        assert!(events.iter().any(|e| { e.flags }.contains(Flags::IN)));

        // Reuse the descriptor while the old event and upgraded route exist.
        let current = Async::register(original.into_inner().unwrap(), reactor.clone()).unwrap();
        let first = Arc::new(Count::default());
        let replaced = Arc::new(Count::default());
        let last = Arc::new(Count::default());
        let mut a = std::pin::pin!(current.read_with(blocked));
        let mut b = std::pin::pin!(current.read_with(blocked));
        let waker = Waker::from(first.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(a.as_mut().poll(&mut cx).is_pending());
        for count in [&replaced, &last] {
            let waker = Waker::from(count.clone());
            let mut cx = Context::from_waker(&waker);
            assert!(b.as_mut().poll(&mut cx).is_pending());
        }
        held.readers.notify_guarded();
        reactor.dispatch(&mut events);
        for count in [&first, &replaced, &last] {
            assert_eq!(count.0.load(Ordering::Relaxed), 0);
        }

        // The byte remains readable. Only the new token can wake the pair.
        reactor.wait(&mut events, timeout).unwrap();
        reactor.dispatch(&mut events);
        assert_eq!(first.0.load(Ordering::Relaxed), 1);
        assert_eq!(replaced.0.load(Ordering::Relaxed), 0);
        assert_eq!(last.0.load(Ordering::Relaxed), 1);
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
        assert!(reactor.table.lock().unwrap().live.is_empty());
        for result in [read.as_mut().poll(&mut cx), write.as_mut().poll(&mut cx)] {
            assert!(
                matches!(result, Poll::Ready(Err(e)) if e.raw_os_error()==Some(Errno::IO.raw_os_error()))
            );
        }
        assert!(Async::register(b, reactor).is_err());
    }

    #[test]
    fn failure_during_retry_cannot_strand_a_new_listener() {
        let reactor = Reactor::create().unwrap();
        let (a, _b) = UnixStream::pair().unwrap();
        let fd = Async::register(a, reactor.clone()).unwrap();
        let mut calls = 0;
        let mut op = std::pin::pin!(fd.read_with(|s| {
            calls += 1;
            if calls == 2 {
                reactor.fail(Errno::IO);
            }
            blocked(s)
        }));
        assert!(matches!(
            op.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err(_))
        ));
    }

    #[test]
    fn interrupt_after_failure_cannot_restart_forever() {
        let reactor = Reactor::create().unwrap();
        let (a, _b) = UnixStream::pair().unwrap();
        let fd = Async::register(a, reactor.clone()).unwrap();
        let mut calls = 0;
        let result: io::Result<()> = crate::LocalExecutor::new().run_until(fd.read_with(|s| {
            calls += 1;
            match calls {
                1 => blocked(s),
                2 => {
                    reactor.fail(Errno::IO);
                    Err(io::ErrorKind::Interrupted.into())
                }
                _ => panic!("retried a dead driver"),
            }
        }));
        assert_eq!(
            result.unwrap_err().raw_os_error(),
            Some(Errno::IO.raw_os_error())
        );
    }

    #[test]
    fn hostile_callback_cannot_interrupt_failure_broadcast() {
        struct Hostile;
        impl Drop for Hostile {
            fn drop(&mut self) {
                panic!("panic payload")
            }
        }
        struct Broken;
        impl Wake for Broken {
            fn wake(self: Arc<Self>) {
                std::panic::panic_any(Hostile);
            }
        }
        let reactor = Reactor::create().unwrap();
        let (a, _b) = UnixStream::pair().unwrap();
        let fd = Async::register(a, reactor.clone()).unwrap();
        let mut read = std::pin::pin!(fd.read_with(blocked));
        let mut peer = std::pin::pin!(fd.read_with(blocked));
        let old = Arc::new(Count::default());
        let live = Arc::new(Count::default());
        let mut write = std::pin::pin!(fd.write_with(blocked));
        let count = Arc::new(Count::default());
        assert!(read
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(Arc::new(Broken))))
            .is_pending());
        for target in [&old, &live] {
            let waker = Waker::from(Arc::clone(target));
            let mut cx = Context::from_waker(&waker);
            assert!(peer.as_mut().poll(&mut cx).is_pending());
        }
        assert!(write
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(count.clone())))
            .is_pending());
        reactor.fail(Errno::IO);
        assert_eq!(old.0.load(Ordering::Relaxed), 0);
        assert_eq!(live.0.load(Ordering::Relaxed), 1);
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        let mut cx = Context::from_waker(Waker::noop());
        for op in [read.as_mut(), peer.as_mut()] {
            assert!(matches!(op.poll(&mut cx), Poll::Ready(Err(_))));
        }
        assert!(matches!(write.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
    }
}
