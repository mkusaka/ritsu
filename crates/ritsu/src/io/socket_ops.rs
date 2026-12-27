pub(super) fn check(fd: &impl AsFd, mask: PollFlags) -> io::Result<()> {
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

impl Async<TcpStream> {
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        let domain = if addr.is_ipv4() {
            AddressFamily::INET
        } else {
            AddressFamily::INET6
        };
        Self::established(connect(domain, &addr)?).await
    }

    /// Wait for a connection attempt that has already started.
    pub(super) async fn established(fd: OwnedFd) -> io::Result<Self> {
        let stream = Self::new(fd.into())?;
        stream.writable().await?;
        if let Some(e) = stream.get_ref().take_error()? {
            return Err(e);
        }
        stream.get_ref().peer_addr()?;
        Ok(stream)
    }
}
impl Async<UnixStream> {
    pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let addr = net::SocketAddrUnix::new(path.as_ref())?;
        let stream = Self::new(connect(AddressFamily::UNIX, &addr)?.into())?;
        stream.writable().await?;
        if let Some(e) = stream.get_ref().take_error()? {
            return Err(e);
        }
        stream.get_ref().peer_addr()?;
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
#[test]
fn delayed_dispatch_cannot_wake_a_reused_descriptor() {
    use std::{
        future::Future,
        sync::atomic::{AtomicUsize, Ordering},
        task::{Context, Wake, Waker},
    };

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    // Pause dispatch after upgrading the registry entry. No background poller
    // runs on this private reactor, so every wake below has a known source.
    let reactor = Reactor::create().unwrap();
    let (stream, _peer) = UnixStream::pair().unwrap();
    let mut fd = Async::register(stream, reactor.clone()).unwrap();
    let mut held = Vec::new();
    for _ in 0..8 {
        let id = reactor.table.lock().unwrap().high;
        let old = lookup(&reactor.table.lock().unwrap().live, id)
            .and_then(Weak::upgrade)
            .unwrap();
        held.push(old);
        let stream = fd.into_inner().unwrap();
        fd = Async::register(stream, reactor.clone()).unwrap();
        assert!(reactor.table.lock().unwrap().high > id);
        assert!(lookup(&reactor.table.lock().unwrap().live, id).is_none());
    }

    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let blocked = |_: &UnixStream| Err::<(), _>(io::Error::from(io::ErrorKind::WouldBlock));
    let mut read = std::pin::pin!(fd.read_with(blocked));
    let mut write = std::pin::pin!(fd.write_with(blocked));
    assert!(read.as_mut().poll(&mut cx).is_pending());
    assert!(write.as_mut().poll(&mut cx).is_pending());
    for interest in held.into_iter().rev() {
        interest.readers.notify_guarded();
        interest.writers.notify_guarded();
    }
    assert_eq!(count.0.load(Ordering::Relaxed), 0);
    fd.interest.readers.notify_guarded();
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    fd.interest.writers.notify_guarded();
    assert_eq!(count.0.load(Ordering::Relaxed), 2);
}
