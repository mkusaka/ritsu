//! Connections for the suites. Most cases use Unix sockets.
//!
//! Every closed TCP connection keeps a local port busy for a while, and all
//! programs on the machine share them. TCP is therefore rationed.

use crate::harness::{environment_problem, lock};
use ritsu::io::{
    AsyncRead, AsyncWrite, OwnedReadHalf, OwnedWriteHalf, TcpListener, TcpStream, UnixListener,
    UnixStream,
};
use std::{
    io,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// TCP connections that one test process may open, and how many per minute.
const PER_RUN: usize = 200;
const PER_MINUTE: usize = 100;

struct Budget {
    left: usize,
    minute: Instant,
    used: usize,
}
static BUDGET: Mutex<Option<Budget>> = Mutex::new(None);

/// Reserve TCP connections before a case opens them. If this returns false,
/// use a Unix socket or skip the case.
pub fn allow_tcp(connections: usize) -> bool {
    let mut budget = lock(&BUDGET);
    let budget = budget.get_or_insert_with(|| Budget {
        left: std::env::var("RITSU_STRESS_TCP").map_or(PER_RUN, |text| {
            text.parse().expect("RITSU_STRESS_TCP is a number")
        }),
        minute: Instant::now(),
        used: 0,
    });
    if budget.minute.elapsed() >= Duration::from_secs(60) {
        (budget.minute, budget.used) = (Instant::now(), 0);
    }
    let granted = connections <= budget.left && budget.used + connections <= PER_MINUTE;
    if granted {
        budget.left -= connections;
        budget.used += connections;
    }
    granted
}

/// Pass a result on unless the machine has no free port.
pub fn local_ports<T>(result: io::Result<T>) -> io::Result<T> {
    if let Err(error) = &result {
        if error.kind() == io::ErrorKind::AddrNotAvailable {
            environment_problem("no local TCP port is free");
        }
    }
    result
}

pub fn loopback() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}

/// A connected TCP pair. The caller has reserved one connection.
pub async fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = local_ports(TcpListener::bind(loopback())).unwrap();
    let address = listener.local_addr().unwrap();
    let client = local_ports(TcpStream::connect(address).await).unwrap();
    (client, listener.accept().await.unwrap().0)
}

/// A new directory in a place with a short name, as socket paths require.
pub struct Temp(pub PathBuf);
impl Temp {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("/tmp/rs-{}-{id}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A stream of either kind.
#[derive(Debug)]
pub enum Socket {
    Tcp(TcpStream),
    Unix(UnixStream),
}
impl AsyncRead for Socket {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(dst).await,
            Self::Unix(stream) => stream.read(dst).await,
        }
    }
}
impl AsyncWrite for Socket {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(src).await,
            Self::Unix(stream) => stream.write(src).await,
        }
    }
    async fn close_write(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.close_write().await,
            Self::Unix(stream) => stream.close_write().await,
        }
    }
}

impl Socket {
    /// Divide it into halves that work independently.
    pub fn into_split(self) -> (SocketReader, SocketWriter) {
        match self {
            Self::Tcp(stream) => {
                let (reader, writer) = stream.into_split();
                (SocketReader::Tcp(reader), SocketWriter::Tcp(writer))
            }
            Self::Unix(stream) => {
                let (reader, writer) = stream.into_split();
                (SocketReader::Unix(reader), SocketWriter::Unix(writer))
            }
        }
    }
}

pub enum SocketReader {
    Tcp(OwnedReadHalf<TcpStream>),
    Unix(OwnedReadHalf<UnixStream>),
}
impl AsyncRead for SocketReader {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(half) => half.read(dst).await,
            Self::Unix(half) => half.read(dst).await,
        }
    }
}
pub enum SocketWriter {
    Tcp(OwnedWriteHalf<TcpStream>),
    Unix(OwnedWriteHalf<UnixStream>),
}
impl AsyncWrite for SocketWriter {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(half) => half.write(src).await,
            Self::Unix(half) => half.write(src).await,
        }
    }
    async fn close_write(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(half) => half.close_write().await,
            Self::Unix(half) => half.close_write().await,
        }
    }
}

/// A listener of either kind.
pub enum Door {
    Tcp(TcpListener),
    Unix(UnixListener, Arc<Temp>),
}
impl Door {
    /// The caller has reserved all connections if `tcp` is true.
    pub fn open(tcp: bool) -> Self {
        if tcp {
            Self::Tcp(local_ports(TcpListener::bind(loopback())).unwrap())
        } else {
            let temp = Arc::new(Temp::new());
            Self::Unix(UnixListener::bind(temp.0.join("s")).unwrap(), temp)
        }
    }
    pub fn dialer(&self) -> Dialer {
        match self {
            Self::Tcp(listener) => Dialer::Tcp(listener.local_addr().unwrap()),
            Self::Unix(_, temp) => Dialer::Unix(temp.clone()),
        }
    }
    pub async fn accept(&self) -> io::Result<Socket> {
        match self {
            Self::Tcp(listener) => Ok(Socket::Tcp(listener.accept().await?.0)),
            Self::Unix(listener, _) => Ok(Socket::Unix(listener.accept().await?)),
        }
    }
}

/// Where a [`Door`] is. It stays valid after the door closed.
#[derive(Clone)]
pub enum Dialer {
    Tcp(SocketAddr),
    Unix(Arc<Temp>),
}
impl Dialer {
    pub async fn connect(&self) -> io::Result<Socket> {
        match self {
            Self::Tcp(address) => local_ports(TcpStream::connect(*address).await).map(Socket::Tcp),
            Self::Unix(temp) => UnixStream::connect(temp.0.join("s"))
                .await
                .map(Socket::Unix),
        }
    }
}
