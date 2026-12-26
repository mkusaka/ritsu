//! Edge-triggered Linux readiness. The table never owns a user descriptor.
use crate::primitives::Event;
use rustix::{
    buffer::spare_capacity,
    event::{
        epoll::{self, EventFlags as Flags},
        poll, PollFd, PollFlags, Timespec,
    },
    io::{ioctl_fionbio, Errno},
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
    sync::{Arc, Mutex, Weak},
};

include!("readiness_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
readiness_steps!(rust_items);

#[derive(Default)]
struct Interest {
    readers: Event,
    writers: Event,
}

#[derive(Default)]
struct Table {
    high: u64,
    live: HashMap<u64, Weak<Interest>>,
}
struct Reactor {
    epoll: OwnedFd,
    table: Mutex<Table>,
}
impl Reactor {
    fn get() -> io::Result<Arc<Self>> {
        static REACTOR: Mutex<Option<Arc<Reactor>>> = Mutex::new(None);
        let mut shared = REACTOR.lock().unwrap();
        if let Some(reactor) = shared.as_ref() {
            return Ok(reactor.clone());
        }
        let reactor = Arc::new(Self {
            epoll: epoll::create(epoll::CreateFlags::CLOEXEC)?,
            table: Mutex::default(),
        });
        let worker = reactor.clone();
        std::thread::Builder::new()
            .name("ritsu-epoll".into())
            .spawn(move || worker.run())?;
        *shared = Some(reactor.clone());
        Ok(reactor)
    }
    fn run(&self) {
        let mut events = Vec::with_capacity(256);
        loop {
            match epoll::wait(&self.epoll, spare_capacity(&mut events), None) {
                Ok(_) => (),
                Err(Errno::INTR) => continue,
                Err(e) => panic!("epoll_wait failed: {e}"),
            }
            for event in events.drain(..) {
                let id = event.data.u64();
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
    pub fn new(fd: T) -> io::Result<Self> {
        ioctl_fionbio(&fd, true)?;
        let reactor = Reactor::get()?;
        let interest = Arc::new(Interest::default());
        let token = {
            let mut table = reactor.table.lock().unwrap();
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
        source: &Event,
        mut op: impl FnMut(&T) -> io::Result<R>,
    ) -> io::Result<R> {
        crate::coop::checkpoint().await;
        let mut listener = None;
        loop {
            match op(&self.fd) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    // Always recheck after subscription, even if the edge has already fired.
                    if let Some(wait) = wait_if_registered(&mut listener) {
                        wait.await;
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
