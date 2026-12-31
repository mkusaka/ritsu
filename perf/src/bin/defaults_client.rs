//! Load generator for defaults_server. It always runs on two current-thread
//! Tokio runtimes, so only the server differs between variants.
//!
//! Every frame carries a sequence number that the reply must repeat. The
//! reply also names the worker that owns the connection. Requests sent within
//! the window count, however late their reply is. In paced mode a request
//! that could not be sent on time is measured from its scheduled time.
#![forbid(unsafe_code)]
use std::{
    future::poll_fn,
    io::{self, BufRead, Write},
    pin::Pin,
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpStream, UnixStream},
    task::JoinSet,
};

const THREADS: usize = 2;
/// How long a load that jumps stays at one rate.
const PHASE: Duration = Duration::from_millis(50);
const DRAIN: Duration = Duration::from_secs(15);

trait Wire: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Wire for T {}

#[derive(Clone)]
struct Options {
    path: String,
    connections: usize,
    payload: usize,
    /// Requests per second over all connections. Zero is a closed loop.
    rate: f64,
    /// The rate of every other phase, for a load that jumps.
    other: f64,
    idle: bool,
    warm: Duration,
    window: Duration,
}

/// What one connection saw during the window.
#[derive(Default)]
struct Seen {
    owner: usize,
    /// Replies that arrived within the window.
    inside: u64,
    nanos: Vec<u64>,
    /// When each request of the window was sent, in nanoseconds from the start.
    sent: Vec<u64>,
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    trace: Vec<(u64, u64, u128, u128)>,
}

struct Peer {
    socket: Pin<Box<dyn Wire>>,
    frame: Vec<u8>,
    sequence: u64,
}

impl Peer {
    async fn exchange(&mut self) -> usize {
        self.sequence += 1;
        let expected = self.sequence.to_le_bytes();
        self.frame[8..16].copy_from_slice(&expected);
        let mut sent = 0;
        while sent < self.frame.len() {
            let rest = &self.frame[sent..];
            let n = poll_fn(|cx| self.socket.as_mut().poll_write(cx, rest)).await;
            sent += n.unwrap();
        }
        self.frame[8..16].fill(0);
        let mut reply = ReadBuf::new(&mut self.frame);
        while reply.remaining() > 0 {
            let before = reply.remaining();
            poll_fn(|cx| self.socket.as_mut().poll_read(cx, &mut reply))
                .await
                .unwrap();
            assert!(reply.remaining() < before, "server closed a connection");
        }
        assert_eq!(self.frame[8..16], expected, "misrouted reply");
        self.frame[0] as usize
    }
}

async fn connect(options: &Options, id: usize) -> Peer {
    let socket: Pin<Box<dyn Wire>> = if let Some(address) = options.path.strip_prefix("tcp:") {
        let socket = TcpStream::connect(address).await.unwrap();
        socket.set_nodelay(true).unwrap();
        Box::pin(socket)
    } else {
        Box::pin(UnixStream::connect(&options.path).await.unwrap())
    };
    let mut peer = Peer {
        socket,
        frame: vec![0; options.payload],
        sequence: (id as u64) << 32,
    };
    // One connection at a time, so the backlog cannot overflow.
    peer.exchange().await;
    peer
}

async fn run(mut peer: Peer, options: Options, id: usize, start: Instant) -> Seen {
    let begin = start + options.warm;
    let end = begin + options.window;
    let mut seen = Seen::default();
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    let trace = std::env::var_os("QUOTA_TRACE_DIR").is_some();
    if options.idle {
        tokio::time::sleep_until((end + Duration::from_millis(200)).into()).await;
        seen.owner = peer.exchange().await;
        return seen;
    }
    let each = |rate: f64| Duration::from_secs_f64(options.connections as f64 / rate);
    let period = (options.rate > 0.0).then(|| each(options.rate));
    // Spread the first requests over one period.
    let offset = |period: Duration| period.mul_f64(id as f64 / options.connections as f64);
    let mut due = start + period.map_or(Duration::ZERO, offset);
    loop {
        let mut sent = Instant::now();
        if let Some(period) = period {
            if sent < due {
                tokio::time::sleep_until(due.into()).await;
                // The timer of the client is not the server's latency.
                sent = Instant::now();
            } else {
                sent = due;
            }
            let phase = (due - start).as_nanos() / PHASE.as_nanos();
            due += if phase % 2 == 1 {
                each(options.other)
            } else {
                period
            };
        }
        if sent >= end {
            return seen;
        }
        // A request that is late counts from the time when it was due, but arrives now.
        let begun = Instant::now();
        seen.owner = peer.exchange().await;
        let done = Instant::now();
        if done >= begin && done < end {
            seen.inside += 1;
        }
        if sent >= begin {
            #[cfg(all(target_os = "linux", feature = "quota-trace"))]
            if trace {
                use rustix::time::{clock_gettime, ClockId};
                let time = clock_gettime(ClockId::Monotonic);
                let ns = time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64;
                seen.trace.push((
                    peer.sequence,
                    ns,
                    (done - sent).as_nanos(),
                    (begun - sent).as_nanos(),
                ));
            }
            seen.nanos.push((done - sent).as_nanos() as u64);
            seen.sent.push((begun - start).as_nanos() as u64);
        }
    }
}

fn worker(index: usize, options: Options, ready: Arc<Barrier>) -> (Instant, Vec<Seen>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut peers = Vec::new();
        for id in (index..options.connections).step_by(THREADS) {
            peers.push((id, connect(&options, id).await));
        }
        // Once for the end of setup and once for the start of the load.
        ready.wait();
        ready.wait();
        let start = Instant::now();
        let mut jobs = JoinSet::new();
        for (id, peer) in peers {
            jobs.spawn(run(peer, options.clone(), id, start));
        }
        let mut all = Vec::new();
        let limit = options.warm + options.window + DRAIN;
        let drained = tokio::time::timeout(limit, async {
            while let Some(seen) = jobs.join_next().await {
                all.push(seen.unwrap());
            }
        });
        drained.await.expect("a reply never arrived");
        (start, all)
    })
}

fn say(line: &str) {
    println!("{line}");
    io::stdout().flush().unwrap();
}

fn percentile(sorted: &[u64], fraction: f64) -> f64 {
    let index = ((sorted.len() as f64 * fraction) as usize).min(sorted.len().max(1) - 1);
    sorted.get(index).map_or(0.0, |&n| n as f64 / 1000.0)
}

/// Latencies in microseconds.
fn latency(name: &str, seen: &[Seen], owner: Option<usize>) {
    let chosen = seen.iter().filter(|s| owner.is_none_or(|o| s.owner == o));
    let mut nanos: Vec<_> = chosen.flat_map(|s| s.nanos.iter().copied()).collect();
    nanos.sort_unstable();
    println!(
        "latency {name} {} {:.1} {:.1} {:.1} {:.1}",
        nanos.len(),
        percentile(&nanos, 0.5),
        percentile(&nanos, 0.99),
        percentile(&nanos, 0.999),
        percentile(&nanos, 1.0)
    );
}

/// Mean and p90 of all, in microseconds. A line of its own, because the other one is older.
fn average(seen: &[Seen]) {
    let mut nanos: Vec<_> = seen.iter().flat_map(|s| s.nanos.iter().copied()).collect();
    nanos.sort_unstable();
    let sum: f64 = nanos.iter().map(|&time| time as f64).sum();
    let mean = sum / nanos.len().max(1) as f64 / 1000.0;
    println!("average {mean:.1} {:.1}", percentile(&nanos, 0.9));
}

/// How the requests really arrive: the part that was sent less than 25 us after the one before,
/// over all connections. Near one for bursts and for a closed load, near zero for requests
/// that come one by one, up to about 30,000 in a second. multicore_client counts the same.
fn arrivals(seen: &[Seen], start: &[Instant]) {
    let first = start.iter().min().copied().unwrap_or_else(Instant::now);
    let mut sent: Vec<u64> = seen
        .iter()
        .zip(start)
        .flat_map(|(seen, start)| {
            let offset = (*start - first).as_nanos() as u64;
            seen.sent.iter().map(move |at| at + offset)
        })
        .collect();
    sent.sort_unstable();
    let near = sent
        .windows(2)
        .filter(|pair| pair[1] - pair[0] < 25_000)
        .count();
    let share = near as f64 / sent.len().max(1) as f64;
    println!("arrivals {} {share:.3}", sent.len());
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [path, connections, payload, load, warm, window] = &args[..] else {
        panic!(
            "usage: PATH|tcp:ADDRESS CONNECTIONS PAYLOAD idle|closed|RATE[-RATE] WARM_MS WINDOW_MS"
        );
    };
    let millis = |text: &String| Duration::from_millis(text.parse().unwrap());
    let (rate, other) = match load.as_str() {
        "idle" | "closed" => (0.0, 0.0),
        text => {
            let (first, second) = text.split_once('-').unwrap_or((text, text));
            (first.parse().unwrap(), second.parse().unwrap())
        }
    };
    let options = Options {
        path: path.clone(),
        connections: connections.parse().unwrap(),
        payload: payload.parse().unwrap(),
        rate,
        other,
        idle: load == "idle",
        warm: millis(warm),
        window: millis(window),
    };
    let ready = Arc::new(Barrier::new(THREADS + 1));
    let threads: Vec<_> = (0..THREADS)
        .map(|index| {
            let (options, ready) = (options.clone(), ready.clone());
            thread::spawn(move || worker(index, options, ready))
        })
        .collect();
    ready.wait();
    say("connected");
    // The driver answers once the server runs its background load.
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "go");
    ready.wait();
    thread::sleep(options.warm);
    say("begin");
    thread::sleep(options.window);
    say("end");
    let (mut seen, mut starts) = (Vec::new(), Vec::new());
    for thread in threads {
        let (start, part) = thread.join().unwrap();
        starts.extend(vec![start; part.len()]);
        seen.extend(part);
    }
    assert_eq!(seen.len(), options.connections);
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    if let Some(dir) = std::env::var_os("QUOTA_TRACE_DIR") {
        let path = std::path::PathBuf::from(dir).join("client-burst.tsv");
        let mut out = io::BufWriter::new(std::fs::File::create(path).unwrap());
        for (sequence, ns, latency, lag) in seen.iter().flat_map(|s| &s.trace) {
            writeln!(out, "{sequence}\t{ns}\t{latency}\t{lag}").unwrap();
        }
        out.flush().unwrap();
    }
    let inside: u64 = seen.iter().map(|s| s.inside).sum();
    let counts = || seen.iter().map(|s| s.inside);
    println!(
        "replies {inside} {} {}",
        counts().min().unwrap_or(0),
        counts().max().unwrap_or(0)
    );
    latency("all", &seen, None);
    latency("owner0", &seen, Some(0));
    latency("owner1", &seen, Some(1));
    average(&seen);
    arrivals(&seen, &starts);
    say("done");
}
