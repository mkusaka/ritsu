include!("connection_steps.rs");
macro_rules! connection_items {
    ($($item:item)*) => { $($item)* };
}
connection_steps!(connection_items);

pub(super) fn check(fd: &impl AsFd, mask: PollFlags) -> io::Result<()> {
    let count = poll(&mut [PollFd::new(fd, mask)], Some(&Timespec::default()))?;
    if !poll_ready(count) {
        Err(io::ErrorKind::WouldBlock.into())
    } else {
        Ok(())
    }
}

impl Async<TcpListener> {
    /// See [`TcpListener::bind`](super::TcpListener::bind).
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Self::new(TcpListener::bind(addr)?)
    }
    /// See [`TcpListener::accept`](super::TcpListener::accept).
    pub async fn accept(&self) -> io::Result<(Async<TcpStream>, SocketAddr)> {
        let (stream, addr) = self.accept_held(|_| Some(None)).await?;
        Ok((stream.expect("admitted"), addr))
    }
    /// [accept](Self::accept), closing the socket if `admit` says None.
    pub(super) async fn accept_held(
        &self,
        admit: impl FnOnce(SocketAddr) -> Option<Option<Held>>,
    ) -> io::Result<(Option<Async<TcpStream>>, SocketAddr)> {
        #[cfg(target_os = "linux")]
        {
            let flags = SocketFlags::NONBLOCK | SocketFlags::CLOEXEC;
            let (fd, peer) = self
                .read_with(|listener| Ok(net::acceptfrom_with(listener, flags)?))
                .await?;
            let addr = peer.ok_or(io::ErrorKind::InvalidData)?.try_into()?;
            let stream = match admit(addr) {
                Some(held) => Some(Async::from_nonblocking(fd.into(), held)?),
                None => None,
            };
            Ok((stream, addr))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let (s, a) = self.read_with(TcpListener::accept).await?;
            let stream = match admit(a) {
                Some(held) => Some(Async::new_held(s, held)?),
                None => None,
            };
            Ok((stream, a))
        }
    }
}

impl Async<TcpStream> {
    /// See [`TcpStream::connect`](super::TcpStream::connect).
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        let domain = if addr.is_ipv4() {
            AddressFamily::INET
        } else {
            AddressFamily::INET6
        };
        Self::established(connect(domain, &addr)?.0).await
    }

    /// Wait for a connection attempt that has already started.
    pub(super) async fn established(fd: OwnedFd) -> io::Result<Self> {
        let stream = Self::new(fd.into())?;
        stream.writable().await?;
        let status = stream.get_ref().take_error();
        connected(stream, status, |s| s.get_ref().peer_addr())
    }
}
impl Async<UnixStream> {
    /// See [`UnixStream::connect`](super::UnixStream::connect).
    pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let addr = net::SocketAddrUnix::new(path.as_ref())?;
        let (fd, pending) = connect(AddressFamily::UNIX, &addr)?;
        let stream = Self::new(fd.into())?;
        // A local connection is normally complete here. If the listener
        // closes at the same moment, macOS can report success for a socket
        // that never becomes writable, so wait only for a pending one.
        if pending {
            stream.writable().await?;
        }
        let status = stream.get_ref().take_error();
        connected(stream, status, |s| s.get_ref().peer_addr())
    }
}
impl Async<UnixListener> {
    /// See [`UnixListener::accept`](super::UnixListener::accept).
    pub async fn accept(&self) -> io::Result<(Async<UnixStream>, LocalAddr)> {
        let (s, a) = self.read_with(UnixListener::accept).await?;
        Ok((Async::new(s)?, a))
    }
}

// No real descriptor is needed to exercise error priority and ownership.
#[cfg(test)]
#[test]
fn connection_outcome_keeps_the_first_error_and_transfers_one_owner() {
    use std::rc::Rc;
    let owner = Rc::new(());
    for status in [Err(7), Ok(Some(7))] {
        let result = connected(owner.clone(), status, |_| -> Result<(), i32> {
            panic!("peer probe after socket error")
        });
        assert_eq!(result, Err(7));
        assert_eq!(Rc::strong_count(&owner), 1);
    }
    let failed = connected(owner.clone(), Ok(None), |_| Err::<(), _>(9));
    assert_eq!(failed, Err(9));
    assert_eq!(Rc::strong_count(&owner), 1);
    let live = connected(owner.clone(), Ok(None), |_| Ok::<_, i32>(())).unwrap();
    assert!(Rc::ptr_eq(&owner, &live));
    assert_eq!(Rc::strong_count(&owner), 2);
}
