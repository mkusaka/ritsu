use super::*;
use futures_util::{stream, TryStreamExt};
use std::future::Future;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[cfg(feature = "census")]
#[global_allocator]
static HEAP: &stats_alloc::StatsAlloc<std::alloc::System> = &stats_alloc::INSTRUMENTED_SYSTEM;

const SLOW_BYTES: usize = 8 * MIB;
const WRITE_DEADLINE: Duration = Duration::from_secs(3);
const LIMIT: usize = 10;
const SLOW: usize = 2;
const WINDOW_REPLIES: u64 = 10;

fn heap_bytes() -> i128 {
    #[cfg(feature = "census")]
    {
        let s = HEAP.stats();
        s.bytes_allocated as i128 - s.bytes_deallocated as i128
    }
    #[cfg(not(feature = "census"))]
    {
        -1
    }
}

#[cfg(feature = "census")]
pub(super) fn allocation_totals() {
    let s = HEAP.stats();
    line(format_args!(
        "{},{},{},{},{}",
        s.allocations, s.deallocations, s.reallocations, s.bytes_allocated, s.bytes_deallocated
    ));
}

/// Free bytes that glibc still holds in all arenas, large and small, Rust and foreign.
#[cfg(feature = "census")]
pub(super) fn allocator_free() -> usize {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: the call takes no pointer and only reads each arena under its lock.
    return unsafe { libc::mallinfo2() }.fordblks;
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    panic!("allocator statistics need glibc");
}

/// Leaks touched memory that the Rust allocator does not count.
#[cfg(feature = "census")]
pub(super) fn leak_foreign() {
    // SAFETY: the block is checked and written only within its size.
    unsafe {
        let p = libc::malloc(SLOW_BYTES);
        assert!(!p.is_null());
        std::hint::black_box(libc::memset(p, 0x5a, SLOW_BYTES));
    }
}

fn census_barrier(phase: &str) -> Result<()> {
    let heap = heap_bytes();
    barrier(format_args!("{phase},{heap}"))
}

pub(super) fn snapshot(c: &Counts, tasks: usize) {
    let heap = heap_bytes();
    let counts = [
        &c.accepted,
        &c.finished,
        &c.ready,
        &c.replies,
        &c.errors,
        &c.refused,
        &c.timers,
        &c.charged,
        &c.deadlines,
    ];
    for n in counts {
        print!("{},", n.load(Relaxed));
    }
    line(format_args!("{tasks},{heap}"));
}

struct WriteDeadline<S, F, Sleep> {
    io: S,
    sleep: Sleep,
    timer: Option<Pin<Box<F>>>,
    counts: Arc<Counts>,
}
impl<S, F, Sleep> WriteDeadline<S, F, Sleep> {
    fn clear_timer(&mut self) {
        if self.timer.take().is_some() {
            self.counts.timers.fetch_sub(1, Relaxed);
        }
    }
}
impl<S, F, Sleep> Drop for WriteDeadline<S, F, Sleep> {
    fn drop(&mut self) {
        self.clear_timer();
    }
}
impl<S: Socket, F, Sleep: Unpin> TokioRead for WriteDeadline<S, F, Sleep> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_read(cx, buf)
    }
}
impl<S: Socket, F: Future<Output = ()>, Sleep: Fn(Duration) -> F + Unpin> TokioWrite
    for WriteDeadline<S, F, Sleep>
{
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        // The deadline comes first. A poll at the deadline tries the socket again on Ritsu, but
        // not on Tokio, and finds room for bytes that the kernel moved while the peer read nothing.
        let timer = this.timer.as_mut();
        if timer.is_none_or(|t| t.as_mut().poll(cx).is_pending()) {
            if let Poll::Ready(result) = Pin::new(&mut this.io).poll_write(cx, buf) {
                this.clear_timer();
                return Poll::Ready(result);
            }
            if this.timer.is_some() {
                return Poll::Pending;
            }
            this.counts.timers.fetch_add(1, Relaxed);
            let timer = this.timer.insert(Box::pin((this.sleep)(WRITE_DEADLINE)));
            ready!(timer.as_mut().poll(cx));
        }
        this.clear_timer();
        this.counts.deadlines.fetch_add(1, Relaxed);
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_shutdown(cx)
    }
}
struct ChargedBody {
    data: Vec<u8>,
    counts: Arc<Counts>,
}
impl AsRef<[u8]> for ChargedBody {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}
impl Drop for ChargedBody {
    fn drop(&mut self) {
        self.counts
            .charged
            .fetch_sub(self.data.len() as u64, Relaxed);
    }
}

pub(super) async fn serve_overload<F: Future<Output = ()>, S: Socket>(
    socket: impl FnOnce() -> io::Result<S>,
    cell: Cell,
    counts: Arc<Counts>,
    sleep: impl Fn(Duration) -> F + Unpin,
) {
    let result = match socket() {
        Ok(io) => overload_peer(io, cell, counts.clone(), sleep).await,
        Err(err) => Err(err.into()),
    };
    finished(&counts, result);
}

// Match HTTP/1 and the stalled-write policy across runtimes; the timer backend differs.
async fn overload_peer<F: Future<Output = ()>>(
    io: impl Socket,
    cell: Cell,
    counts: Arc<Counts>,
    sleep: impl Fn(Duration) -> F + Unpin,
) -> Result<()> {
    counts.protocol_ready();
    let io = WriteDeadline {
        io,
        sleep,
        timer: None,
        counts: counts.clone(),
    };
    let service = service_fn(move |req: Request<Incoming>| {
        let counts = counts.clone();
        async move {
            if req.uri().path() == "/slow" {
                check(req.into_body(), 0, 0)
                    .await
                    .map_err(|e| io::Error::other(e.to_string()))?;
                let data = payload(0, SLOW_BYTES);
                counts.charged.fetch_add(SLOW_BYTES as u64, Relaxed);
                let body = Bytes::from_owner(ChargedBody { data, counts });
                return Ok(Response::new(Full::new(body)));
            }
            hyper_reply(req, cell, counts)
                .await
                .map_err(|e| io::Error::other(e.to_string()))
        }
    });
    match hyper::server::conn::http1::Builder::new()
        // Keep the charged Bytes in Hyper's write queue instead of copying it into a flat buffer.
        .writev(true)
        .half_close(true)
        .serve_connection(TokioIo::new(io), service)
        .await
    {
        Err(err)
            if std::error::Error::source(&err)
                .and_then(|e| e.downcast_ref::<io::Error>())
                .is_some_and(|e| e.kind() == io::ErrorKind::TimedOut) =>
        {
            Ok(())
        }
        result => Ok(result?),
    }
}

async fn peers(cell: Cell, port: u16, tls: Option<&TlsConnector>, n: usize) -> Result<Vec<Peer>> {
    stream::iter(0..n)
        .map(|_| Peer::connect(cell, port, tls, true))
        .buffer_unordered(64)
        .try_collect()
        .await
}
async fn close(peers: Vec<Peer>) -> Result<()> {
    stream::iter(peers)
        .map(Peer::close)
        .buffer_unordered(64)
        .try_collect()
        .await
}
async fn warm(cell: Cell, peers: &mut [Peer]) -> Result<()> {
    stream::iter(peers.iter_mut().enumerate())
        .map(|(id, p)| p.exchange(cell, id as u64, false))
        .buffer_unordered(64)
        .try_collect()
        .await
}

async fn open_slow(port: u16) -> Result<BufReader<tokio::net::TcpStream>> {
    let mut socket = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    socket
        .write_all(b"GET /slow HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await?;
    let mut reader = BufReader::with_capacity(512, socket);
    let mut header = String::new();
    reader.read_line(&mut header).await?;
    if !header.starts_with("HTTP/1.1 200 ") {
        return Err("slow response did not start".into());
    }
    let mut length = None;
    loop {
        header.clear();
        if reader.read_line(&mut header).await? == 0 {
            return Err("truncated slow response head".into());
        }
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.strip_prefix("content-length: ") {
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    if length != Some(SLOW_BYTES) {
        return Err("wrong slow response length".into());
    }
    Ok(reader)
}

async fn overload(cell: Cell, port: u16, offered: usize, cycles: usize) -> Result<()> {
    for _ in 0..cycles {
        let mut slow = Vec::new();
        for _ in 0..SLOW {
            slow.push(open_slow(port).await?);
        }
        let mut healthy = peers(cell, port, None, LIMIT - SLOW).await?;
        // Keep the admitted sockets open while the rest of the burst arrives.
        stream::iter(LIMIT..offered)
            .map(|_| async {
                let mut refused =
                    tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
                if refused.read(&mut [0]).await? != 0 {
                    return Err::<_, Error>("expected admission close".into());
                }
                Ok(())
            })
            .buffer_unordered(32)
            .try_collect::<()>()
            .await?;
        warm(cell, &mut healthy).await?;
        census_barrier("peak")?;
        close(healthy).await?;
        // Do not drain the slow sockets until the controller confirms server teardown.
        census_barrier("await-deadlines")?;
        for mut socket in slow {
            let mut offset = 0;
            let mut data = [0; 8192];
            loop {
                let n = socket.read(&mut data).await?;
                if n == 0 {
                    break;
                }
                if !piece(0, offset, &data[..n]) {
                    return Err("incorrect partial slow reply".into());
                }
                offset += n;
            }
            if offset == 0 || offset >= SLOW_BYTES {
                return Err("slow reply was not blocked and truncated".into());
            }
        }
        census_barrier("drained")?;
        for _ in 0..2 {
            let start = tokio::time::Instant::now();
            for i in 0..WINDOW_REPLIES {
                tokio::time::sleep_until(start + Duration::from_millis(100 * i)).await;
                let mut p = Peer::open(cell, port, None).await?;
                p.exchange(cell, i, true).await?;
                p.close().await?;
            }
            let end = start + Duration::from_secs(1);
            if tokio::time::Instant::now() > end {
                return Err("recovery window missed a healthy reply".into());
            }
            tokio::time::sleep_until(end).await;
            census_barrier("recovered-window")?;
        }
        census_barrier("cycle-end")?;
    }
    Ok(())
}

pub(super) async fn client(
    cell: Cell,
    cert: &str,
    port: u16,
    n: usize,
    kind: &str,
    cycles: usize,
) -> Result<()> {
    let tls = connector(cell, cert)?;
    let mut preflight = peers(cell, port, tls.as_ref(), 8).await?;
    warm(cell, &mut preflight).await?;
    close(preflight).await?;
    census_barrier("empty")?;
    match kind {
        "overload" => overload(cell, port, n, cycles).await,
        "memory" => {
            for _ in 0..cycles {
                let mut cohort = peers(cell, port, tls.as_ref(), n).await?;
                census_barrier("idle")?;
                warm(cell, &mut cohort).await?;
                census_barrier("warm")?;
                close(cohort).await?;
                census_barrier("drained")?;
            }
            Ok(())
        }
        _ => Err("unknown census kind".into()),
    }
}
