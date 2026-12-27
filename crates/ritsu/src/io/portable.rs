//! One-shot level-triggered polling. The worker owns snapshot duplicates,
//! never a borrow of a descriptor that a cancelled future could close.
use crate::oneshot;
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    io::{fcntl_setfd, Errno, FdFlags},
    net::{self, AddressFamily, SocketType},
};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::{SocketAddr as LocalAddr, UnixListener, UnixStream},
    },
    path::Path,
    sync::{Arc, Mutex},
    thread,
};

include!("poll_steps.rs");
macro_rules! items { ($($item:item)*)=>{$($item)*}; }
poll_steps!(items);
struct Entry {
    fd: Arc<OwnedFd>,
    flags: PollFlags,
    reply: oneshot::Sender<io::Result<()>>,
}
#[derive(Default)]
struct Table {
    high: u64,
    live: BTreeMap<u64, Entry>,
    stopped: bool,
}
struct Driver {
    table: Mutex<Table>,
    signal: UnixStream,
}
struct Running {
    driver: Arc<Driver>,
    worker: thread::JoinHandle<()>,
}
static ACTIVE: Mutex<Option<Running>> = Mutex::new(None);

impl Driver {
    fn signal(&self) {
        loop {
            match (&self.signal).write(&[1]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Ok(1) => return,
                _ => {
                    // Wake the reader with EOF on an unexpected failure.
                    let _ = self.signal.shutdown(std::net::Shutdown::Write);
                    return;
                }
            }
        }
    }
    fn start() -> io::Result<Running> {
        let (input, signal) = UnixStream::pair()?;
        input.set_nonblocking(true)?;
        signal.set_nonblocking(true)?;
        let driver = Arc::new(Driver {
            table: Mutex::default(),
            signal,
        });
        let owner = driver.clone();
        let worker = thread::Builder::new()
            .name("ritsu-poll".into())
            .spawn(move || {
                if let Err(error) = owner.run(input) {
                    let pending = {
                        let mut table = owner.table.lock().unwrap();
                        let Table { stopped, live, .. } = &mut *table;
                        fail_poll(stopped, live)
                    };
                    for entry in pending.into_values() {
                        let _ =
                            crate::blocking::isolated(|| drop(entry.reply.send(Err(error.into()))));
                    }
                }
            })?;
        Ok(Running { driver, worker })
    }
    fn run(&self, mut input: UnixStream) -> Result<(), Errno> {
        // Keep the ownership vectors across polls. PollFd borrows the
        // snapshot, so only its small, common case uses stack storage.
        let mut snapshot = Vec::new();
        let mut ready = Vec::new();
        loop {
            {
                let table = self.table.lock().unwrap();
                if table.stopped {
                    return Ok(());
                }
                snapshot.extend(
                    table
                        .live
                        .iter()
                        .map(|(&id, e)| (id, e.fd.clone(), e.flags)),
                );
            }
            let control = {
                let mut signal = PollFd::new(&input, PollFlags::IN);
                let mut single;
                let mut many;
                let fds: &mut [_] = match snapshot.as_slice() {
                    [] => std::slice::from_mut(&mut signal),
                    [(_, fd, flags)] => {
                        single = [signal, PollFd::new(&**fd, *flags)];
                        &mut single
                    }
                    _ => {
                        many = Vec::with_capacity(snapshot.len() + 1);
                        many.push(signal);
                        many.extend(
                            snapshot
                                .iter()
                                .map(|(_, fd, flags)| PollFd::new(&**fd, *flags)),
                        );
                        &mut many
                    }
                };
                match poll(fds, None) {
                    Err(Errno::INTR) => {
                        snapshot.clear();
                        continue;
                    }
                    Err(e) => return Err(e),
                    Ok(_) => {}
                }
                if !snapshot.is_empty() {
                    let mut table = self.table.lock().unwrap();
                    for ((id, _, _), p) in snapshot.iter().zip(&fds[1..]) {
                        if !p.revents().is_empty() {
                            if let Some(entry) = retire(&mut table.live, *id) {
                                ready.push(entry);
                            }
                        }
                    }
                }
                !fds[0].revents().is_empty()
            };
            snapshot.clear();
            for entry in ready.drain(..) {
                deliver(entry);
            }
            if control {
                // A bounded read keeps a continuous enrollment stream
                // from starving ready clients. The next snapshot is fresh.
                match input.read(&mut [0; 1024]) {
                    Ok(0) => return Err(Errno::PIPE),
                    Err(e)
                        if !matches!(
                            e.kind(),
                            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        return Err(Errno::IO)
                    }
                    _ => {}
                }
            }
        }
    }
}
fn deliver(entry: Entry) {
    drop(entry.fd);
    let _ = crate::blocking::isolated(|| drop(entry.reply.send(Ok(()))));
}

/// Stop the shared poll thread only when no operations are enrolled.
pub fn shutdown_idle_reactor() -> io::Result<bool> {
    let owner = {
        let mut active = ACTIVE.lock().unwrap();
        let Some(running) = active.as_ref() else {
            return Ok(false);
        };
        if running.worker.thread().id() == thread::current().id() {
            return Ok(false);
        }
        let mut table = running.driver.table.lock().unwrap();
        if !table.live.is_empty() {
            return Ok(false);
        }
        table.stopped = true;
        drop(table);
        active.take().unwrap()
    };
    owner.driver.signal();
    owner
        .worker
        .join()
        .map_err(|_| io::Error::other("poll worker panicked"))?;
    Ok(true)
}

struct Registration {
    driver: Arc<Driver>,
    key: u64,
}
struct Wait {
    // Close the receiver before removing its sender to avoid a wake
    // from cancellation itself.
    reply: oneshot::Receiver<io::Result<()>>,
    _registration: Registration,
}
impl Wait {
    fn new(fd: &impl AsFd, flags: PollFlags) -> io::Result<Self> {
        let fd = Arc::new(fd.as_fd().try_clone_to_owned()?);
        let (tx, reply) = oneshot::channel();
        let mut active = ACTIVE.lock().unwrap();
        if active
            .as_ref()
            .is_none_or(|r| r.driver.table.lock().unwrap().stopped)
        {
            *active = Some(Driver::start()?);
        }
        let driver = active.as_ref().unwrap().driver.clone();
        let key = {
            let mut table = driver.table.lock().unwrap();
            if table.stopped {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let key =
                poll_key(table.high).ok_or_else(|| io::Error::other("poll key exhaustion"))?;
            table.high = key;
            table.live.insert(
                key,
                Entry {
                    fd,
                    flags,
                    reply: tx,
                },
            );
            key
        };
        drop(active);
        driver.signal();
        Ok(Self {
            reply,
            _registration: Registration { driver, key },
        })
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        let retired = retire(&mut self.driver.table.lock().unwrap().live, self.key);
        if let Some(entry) = retired {
            self.driver.signal();
            let _ = crate::blocking::isolated(|| drop(entry));
        }
    }
}

fn nonblocking(fd: &impl AsFd) -> io::Result<()> {
    let flags = fcntl_getfl(fd)?;
    if !flags.contains(OFlags::NONBLOCK) {
        fcntl_setfl(fd, flags | OFlags::NONBLOCK)?;
    }
    Ok(())
}
/// Nonblocking descriptor. Do not change status flags through aliases.
pub struct Async<T: AsFd> {
    fd: T,
}
impl<T: AsFd> Async<T> {
    pub fn new(fd: T) -> io::Result<Self> {
        nonblocking(&fd)?;
        Ok(Self { fd })
    }
    pub fn get_ref(&self) -> &T {
        &self.fd
    }
    async fn perform<R>(
        &self,
        flags: PollFlags,
        mut op: impl FnMut(&T) -> io::Result<R>,
    ) -> io::Result<R> {
        loop {
            crate::coop::checkpoint().await;
            match op(&self.fd) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let mut wait = Wait::new(&self.fd, flags)?;
                    (&mut wait.reply)
                        .await
                        .map_err(|_| io::ErrorKind::BrokenPipe)??;
                }
                result => return result,
            }
        }
    }
    pub async fn read_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.perform(PollFlags::IN, op).await
    }
    pub async fn write_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.perform(PollFlags::OUT, op).await
    }
    pub async fn readable(&self) -> io::Result<()> {
        self.read_with(|fd| check(fd, PollFlags::IN)).await
    }
    pub async fn writable(&self) -> io::Result<()> {
        self.write_with(|fd| check(fd, PollFlags::OUT)).await
    }
}

/// Start a connection. True means that it is still in progress.
fn connect(
    domain: AddressFamily,
    addr: &impl net::addr::SocketAddrArg,
) -> io::Result<(OwnedFd, bool)> {
    let fd = net::socket(domain, SocketType::STREAM, None)?;
    fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
    nonblocking(&fd)?;
    match net::connect(&fd, addr) {
        Ok(()) => Ok((fd, false)),
        Err(Errno::INPROGRESS) => Ok((fd, true)),
        Err(e) => Err(e.into()),
    }
}
include!("socket_ops.rs");

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        sync::atomic::{AtomicUsize, Ordering},
        task::{Context, Wake, Waker},
        time::Duration,
    };

    #[test]
    fn cancellation_restart_and_socket_families() -> io::Result<()> {
        struct Count(AtomicUsize);
        impl Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(count.clone());
        let (a, mut b) = UnixStream::pair()?;
        let a = Async::new(a)?;
        for _ in 0..64 {
            let mut read = std::pin::pin!(a.readable());
            assert!(read
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            assert!(!shutdown_idle_reactor()?);
        }
        assert_eq!(count.0.load(Ordering::Relaxed), 0);
        assert!(shutdown_idle_reactor()?);
        let ex = crate::LocalExecutor::new();
        // Stop the real control stream with live clients. All surviving
        // replies must observe EPIPE even if a neighbor is cancelled.
        let mut clients = (0..32)
            .map(|_| Wait::new(a.get_ref(), PollFlags::IN))
            .collect::<io::Result<Vec<_>>>()?;
        let driver = clients[0]._registration.driver.clone();
        driver.signal.shutdown(std::net::Shutdown::Write)?;
        ex.run_until(crate::io::timeout(Duration::from_secs(10), async {
            drop(clients.pop());
            for mut client in clients {
                let failure = (&mut client.reply).await.unwrap().unwrap_err();
                assert_eq!(failure.kind(), io::ErrorKind::BrokenPipe);
            }
        }))
        .unwrap();
        assert!(driver.table.lock().unwrap().live.is_empty());
        // Re-enrollment replaces the failed worker without explicit shutdown.
        ex.run_until(crate::io::timeout(Duration::from_secs(10), async {
            let mut pending = std::pin::pin!(a.readable());
            assert!(pending
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            b.write_all(b"x")?;
            pending.await?;
            let mut byte = [0];
            a.read_with(|mut fd| fd.read_exact(&mut byte)).await?;
            assert_eq!(byte, [b'x']);
            let listener = Async::<TcpListener>::bind("127.0.0.1:0".parse().unwrap())?;
            let client = Async::<TcpStream>::connect(listener.get_ref().local_addr()?).await?;
            let (server, _) = listener.accept().await?;
            client.write_with(|mut fd| fd.write(b"y")).await?;
            server.read_with(|mut fd| fd.read_exact(&mut byte)).await?;
            assert_eq!(byte, [b'y']);
            let path = std::env::temp_dir().join(format!("ritsu-poll-{}.sock", std::process::id()));
            let unix = match UnixListener::bind(&path) {
                Ok(listener) => Async::new(listener)?,
                Err(e)
                    if cfg!(target_os = "linux")
                        && e.kind() == io::ErrorKind::PermissionDenied
                        && std::env::var_os("GITHUB_ACTIONS").is_none() =>
                {
                    return Ok(())
                }
                Err(e) => return Err(e),
            };
            let remote = Async::<UnixStream>::connect(&path).await;
            std::fs::remove_file(path)?;
            let _remote = remote?;
            let _local = unix.accept().await?;
            Ok::<_, io::Error>(())
        }))
        .unwrap()?;
        assert!(shutdown_idle_reactor()?);
        Ok(())
    }
}
