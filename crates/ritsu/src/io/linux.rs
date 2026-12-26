//! Edge-triggered Linux readiness. The table never owns a user descriptor.
#[cfg(not(feature = "inline-readiness"))]
use crate::primitives::Event as Edge;
#[cfg(feature = "inline-readiness")]
#[path = "edge.rs"]
mod edge;
#[cfg(feature = "inline-readiness")]
use edge::Edge;
use rustix::{
    buffer::spare_capacity,
    event::{
        epoll::{self, EventFlags as Flags},
        poll, PollFd, PollFlags, Timespec,
    },
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    io::Errno,
    net::{self, AddressFamily, SocketFlags, SocketType},
};
use std::{
    collections::HashMap,
    io,
    net::{SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::{SocketAddr as LocalAddr, UnixListener, UnixStream},
    },
    path::Path,
    sync::{Arc, Mutex, OnceLock, Weak},
};

include!("readiness_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
readiness_steps!(rust_items);
shutdown_steps!(rust_items);

#[derive(Default)]
struct Interest {
    readers: Edge,
    writers: Edge,
}

#[derive(Default)]
struct Table {
    high: u64,
    live: HashMap<u64, Weak<Interest>>,
}
struct Reactor {
    epoll: OwnedFd,
    table: Mutex<Table>,
    failure: OnceLock<Errno>,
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
    use rustix::event::{eventfd, EventfdFlags};
    let (running, signal) = {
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
        // Token zero is reserved. This one-off eventfd imposes no cost
        // on active reactors. Keep it open until the worker has exited.
        let signal = eventfd(1, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
        epoll::add(
            &reactor.epoll,
            &signal,
            epoll::EventData::new_u64(0),
            Flags::IN,
        )?;
        (shared.take().unwrap(), signal)
    };
    running
        .worker
        .join()
        .map_err(|_| io::Error::other("epoll worker panicked"))?;
    drop(signal);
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
            .name("ritsu-epoll".into())
            .spawn(move || worker.run())?;
        *shared = Some(Running {
            reactor: reactor.clone(),
            worker,
        });
        Ok(reactor)
    }
    fn create() -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            epoll: epoll::create(epoll::CreateFlags::CLOEXEC)?,
            table: Mutex::default(),
            failure: OnceLock::new(),
        }))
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
            match epoll::wait(&self.epoll, spare_capacity(&mut events), None) {
                Ok(_) => (),
                Err(Errno::INTR) => continue,
                Err(e) => return self.fail(e),
            }
            for event in events.drain(..) {
                let id = event.data.u64();
                if is_stop(id) {
                    return;
                }
                let Some(interest) = self
                    .table
                    .lock()
                    .unwrap()
                    .live
                    .get(&id)
                    .and_then(Weak::upgrade)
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
        }
    }
}

/// One registered nonblocking descriptor. Wrap only pollable resources.
pub struct Async<T: AsFd> {
    fd: T,
    reactor: Arc<Reactor>,
    token: u64,
    interest: Arc<Interest>,
}
impl<T: AsFd> Drop for Async<T> {
    fn drop(&mut self) {
        self.reactor.table.lock().unwrap().live.remove(&self.token);
        let _ = epoll::delete(&self.reactor.epoll, &self.fd);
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
        Self::register(fd, Reactor::get()?)
    }
    fn register(fd: T, reactor: Arc<Reactor>) -> io::Result<Self> {
        let interest = Arc::new(Interest::default());
        let token = {
            let mut table = reactor.table.lock().unwrap();
            if let Some(error) = reactor.failure.get() {
                return Err((*error).into());
            }
            let token =
                next_token(table.high).ok_or_else(|| io::Error::other("epoll token exhaustion"))?;
            table.high = token;
            epoll::add(
                &reactor.epoll,
                &fd,
                epoll::EventData::new_u64(token),
                Flags::ET | Flags::IN | Flags::OUT | Flags::RDHUP,
            )?;
            table.live.insert(token, Arc::downgrade(&interest));
            token
        };
        Ok(Self {
            fd,
            reactor,
            token,
            interest,
        })
    }
    pub fn get_ref(&self) -> &T {
        &self.fd
    }
    async fn perform<R>(
        &self,
        source: &Edge,
        mut op: impl FnMut(&T) -> io::Result<R>,
    ) -> io::Result<R> {
        crate::coop::checkpoint().await;
        let mut listener = None;
        loop {
            match op(&self.fd) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    retry_interrupted(self.reactor.failure.get().copied())?;
                    crate::coop::checkpoint().await;
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    // Always recheck after subscription, even if the edge has already fired.
                    // A failure before listen is caught by the recheck. A later
                    // failure owns the notification, including before first poll.
                    if let Some(wait) =
                        retry_interest(&mut listener, self.reactor.failure.get().copied())?
                    {
                        wait.await;
                        // A racing edge can settle every listener before
                        // its first poll, even if a peer drains the socket.
                        crate::coop::checkpoint().await;
                    } else {
                        listener = Some(source.listen());
                    }
                }
                result => return result,
            }
        }
    }
    pub async fn read_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.perform(&self.interest.readers, op).await
    }
    pub async fn write_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.perform(&self.interest.writers, op).await
    }
    pub async fn writable(&self) -> io::Result<()> {
        self.write_with(|s| check(s, PollFlags::OUT)).await
    }
    pub async fn readable(&self) -> io::Result<()> {
        self.read_with(|s| check(s, PollFlags::IN)).await
    }
}
fn check(fd: &impl AsFd, mask: PollFlags) -> io::Result<()> {
    if poll(&mut [PollFd::new(fd, mask)], Some(&Timespec::default()))? == 0 {
        Err(io::ErrorKind::WouldBlock.into())
    } else {
        Ok(())
    }
}

impl Async<TcpListener> {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Self::new(TcpListener::bind(addr)?)
    }
    pub async fn accept(&self) -> io::Result<(Async<TcpStream>, SocketAddr)> {
        let (s, a) = self.read_with(TcpListener::accept).await?;
        Ok((Async::new(s)?, a))
    }
}

fn connect(domain: AddressFamily, addr: &impl net::addr::SocketAddrArg) -> io::Result<OwnedFd> {
    let fd = net::socket_with(
        domain,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )?;
    match net::connect(&fd, addr) {
        Ok(()) | Err(Errno::INPROGRESS) => Ok(fd),
        Err(e) => Err(e.into()),
    }
}
impl Async<TcpStream> {
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        let domain = if addr.is_ipv4() {
            AddressFamily::INET
        } else {
            AddressFamily::INET6
        };
        let stream = Self::new(connect(domain, &addr)?.into())?;
        stream.writable().await?;
        if let Some(e) = stream.fd.take_error()? {
            return Err(e);
        }
        stream.fd.peer_addr()?;
        Ok(stream)
    }
}
impl Async<UnixStream> {
    pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let addr = net::SocketAddrUnix::new(path.as_ref())?;
        let stream = Self::new(connect(AddressFamily::UNIX, &addr)?.into())?;
        stream.writable().await?;
        if let Some(e) = stream.fd.take_error()? {
            return Err(e);
        }
        stream.fd.peer_addr()?;
        Ok(stream)
    }
}
impl Async<UnixListener> {
    pub async fn accept(&self) -> io::Result<(Async<UnixStream>, LocalAddr)> {
        let (s, a) = self.read_with(UnixListener::accept).await?;
        Ok((Async::new(s)?, a))
    }
}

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
        let mut write = std::pin::pin!(fd.write_with(blocked));
        let count = Arc::new(Count::default());
        assert!(read
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(Arc::new(Broken))))
            .is_pending());
        assert!(write
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(count.clone())))
            .is_pending());
        reactor.fail(Errno::IO);
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
    }
}
