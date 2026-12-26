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
