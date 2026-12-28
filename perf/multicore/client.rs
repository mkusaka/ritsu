//! Load generator for the echo servers of perf/baseline, for many workers.
//!
//!     multicore_client ADDRESS CONNECTIONS PAYLOAD closed|RATE WARM_MS WINDOW_MS THREADS
//!
//! It follows the protocol of defaults_client: it prints `connected`, waits
//! for `go`, and prints `begin` and `end` around the window. Each thread has its
//! own poll and its own connections and uses no runtime, because the client has
//! to answer faster than the server that it measures.
//!
//! Every frame carries a sequence number that the reply must repeat. A paced
//! request that could not be sent on time because the reply before it was late is
//! measured from its scheduled time. If only the client was late, the request is
//! measured from its real start, and the delay is reported as lag.
//!
//! It also says what a judge needs to trust it: the CPU time of each thread, the
//! lag, and the replies in both halves of the window.
#![forbid(unsafe_code)]
use mio::{net::TcpStream, Events, Interest, Poll, Token};
use rustix::time::{clock_gettime, ClockId};
use std::{
    collections::VecDeque,
    io::{self, BufRead, ErrorKind, Read, Write},
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};

const DRAIN: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct Options {
    address: String,
    connections: usize,
    payload: usize,
    /// Requests per second over all connections. Zero is a closed loop.
    rate: f64,
    warm: Duration,
    window: Duration,
    threads: usize,
}

/// Counts of durations with an error below one percent.
struct Histogram(Vec<u64>);
impl Histogram {
    const BITS: u32 = 7;

    fn new() -> Self {
        Self(vec![0; 64 << Self::BITS])
    }
    fn add(&mut self, time: Duration) {
        let nanos = (time.as_nanos() as u64).max(1);
        let shift = nanos.ilog2().saturating_sub(Self::BITS);
        self.0[((shift as usize) << Self::BITS) + (nanos >> shift) as usize] += 1;
    }
    fn merge(&mut self, other: &Self) {
        for (sum, count) in self.0.iter_mut().zip(&other.0) {
            *sum += count;
        }
    }
    fn total(&self) -> u64 {
        self.0.iter().sum()
    }
    /// Microseconds, the middle of the bucket.
    fn percentile(&self, fraction: f64) -> f64 {
        let mut left = (self.total() as f64 * fraction) as u64;
        for (index, &count) in self.0.iter().enumerate() {
            if left < count {
                // The first two octaves share the unshifted buckets.
                let shift = (index >> Self::BITS).saturating_sub(1) as u32;
                let base = (index - ((shift as usize) << Self::BITS)) as u64;
                return ((base << shift) + (1 << shift) / 2) as f64 / 1000.0;
            }
            left -= count;
        }
        self.0
            .iter()
            .rposition(|&count| count > 0)
            .map_or(0.0, |_| self.percentile(0.999_999_9))
    }
}

struct Seen {
    halves: [u64; 2],
    fewest: u64,
    most: u64,
    latency: Histogram,
    lag: Histogram,
    /// Part of the window that the thread was running.
    busy: f64,
}

struct Peer {
    socket: TcpStream,
    frame: Vec<u8>,
    sequence: u64,
    written: usize,
    read: usize,
    waiting: bool,
    sent: Instant,
    /// Requests whose time came while an earlier one was still on its way.
    owed: VecDeque<Instant>,
    inside: u64,
}

/// A send that does not fit into the socket is finished when it is writable.
fn flush(peer: &mut Peer, poll: &Poll, id: usize) {
    while peer.written < peer.frame.len() {
        match peer.socket.write(&peer.frame[peer.written..]) {
            Ok(n) => peer.written += n,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                let both = Interest::READABLE | Interest::WRITABLE;
                let registry = poll.registry();
                registry
                    .reregister(&mut peer.socket, Token(id), both)
                    .unwrap();
                return;
            }
            Err(error) => panic!("write: {error}"),
        }
    }
}

fn start(peer: &mut Peer, poll: &Poll, id: usize, from: Instant) {
    peer.sequence += 1;
    peer.frame[8..16].copy_from_slice(&peer.sequence.to_le_bytes());
    (peer.written, peer.read, peer.waiting, peer.sent) = (0, 0, true, from);
    flush(peer, poll, id);
}

/// Whether the whole reply has arrived.
fn receive(peer: &mut Peer) -> bool {
    // The server answers only a complete frame, so the buffer is free by now.
    while peer.read < peer.frame.len() {
        match peer.socket.read(&mut peer.frame[peer.read..]) {
            Ok(0) => panic!("the server closed a connection"),
            Ok(n) => peer.read += n,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => return false,
            Err(error) => panic!("read: {error}"),
        }
    }
    let sequence = peer.sequence.to_le_bytes();
    assert_eq!(peer.frame[8..16], sequence, "misrouted reply");
    true
}

fn connect(options: &Options, id: usize, poll: &Poll, token: usize) -> Peer {
    let mut socket = std::net::TcpStream::connect(&options.address).unwrap();
    socket.set_nodelay(true).unwrap();
    let mut frame = vec![0; options.payload];
    let sequence = (id as u64) << 32;
    frame[8..16].copy_from_slice(&sequence.to_le_bytes());
    // One connection at a time, so the backlog cannot overflow.
    socket.write_all(&frame).unwrap();
    socket.read_exact(&mut frame).unwrap();
    socket.set_nonblocking(true).unwrap();
    let mut socket = TcpStream::from_std(socket);
    let registry = poll.registry();
    registry
        .register(&mut socket, Token(token), Interest::READABLE)
        .unwrap();
    Peer {
        socket,
        frame,
        sequence,
        written: 0,
        read: 0,
        waiting: false,
        sent: Instant::now(),
        owed: VecDeque::new(),
        inside: 0,
    }
}

fn cpu_time() -> f64 {
    let time = clock_gettime(ClockId::ThreadCPUTime);
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

fn worker(index: usize, options: Options, ready: Arc<Barrier>) -> Seen {
    let mut poll = Poll::new().unwrap();
    let ids: Vec<_> = (index..options.connections)
        .step_by(options.threads)
        .collect();
    let mut peers: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(token, &id)| connect(&options, id, &poll, token))
        .collect();
    // Once for the end of setup and once for the start of the load.
    ready.wait();
    ready.wait();
    let zero = Instant::now();
    let begin = zero + options.warm;
    let middle = begin + options.window / 2;
    let end = begin + options.window;
    let mut seen = Seen {
        halves: [0; 2],
        fewest: 0,
        most: 0,
        latency: Histogram::new(),
        lag: Histogram::new(),
        busy: 0.0,
    };
    let period = (options.rate > 0.0)
        .then(|| Duration::from_secs_f64(options.connections as f64 / options.rate));
    // Requests are spread over the period. All connections have the same one, so
    // their order never changes.
    let due = |turn: usize| {
        let period = period.unwrap();
        let share = ids[turn % ids.len()] as f64 / options.connections as f64;
        zero + period.mul_f64((turn / ids.len()) as f64 + share)
    };
    let mut turn = 0;
    if period.is_none() {
        for (token, peer) in peers.iter_mut().enumerate() {
            start(peer, &poll, token, Instant::now());
        }
    }
    let mut events = Events::with_capacity(1024);
    let (mut before, mut after) = (None, None);
    loop {
        let now = Instant::now();
        if now >= begin && before.is_none() {
            before = Some(cpu_time());
        }
        if now >= end {
            after = after.or_else(|| Some(cpu_time()));
            if peers.iter().all(|peer| !peer.waiting) {
                break;
            }
            assert!(now < end + DRAIN, "a reply never arrived");
        }
        let mut timeout = Some(Duration::from_millis(100));
        if period.is_some() && now < end && !ids.is_empty() {
            while due(turn) <= now {
                let time = due(turn);
                let token = turn % ids.len();
                let peer = &mut peers[token];
                if peer.waiting {
                    peer.owed.push_back(time);
                } else {
                    let sent = Instant::now();
                    if time >= begin {
                        seen.lag.add(sent - time);
                    }
                    start(peer, &poll, token, sent);
                }
                turn += 1;
            }
            // The timer of the poll counts milliseconds, so the last one is spent polling.
            let left = due(turn).saturating_duration_since(Instant::now());
            let whole = left.as_millis().saturating_sub(1) as u64;
            timeout = Some(Duration::from_millis(whole.min(100)));
        }
        match poll.poll(&mut events, timeout) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => result.unwrap(),
        }
        for event in &events {
            let token = event.token().0;
            let peer = &mut peers[token];
            if event.is_writable() && peer.written < peer.frame.len() {
                flush(peer, &poll, token);
                if peer.written == peer.frame.len() {
                    let registry = poll.registry();
                    registry
                        .reregister(&mut peer.socket, Token(token), Interest::READABLE)
                        .unwrap();
                }
            }
            if !peer.waiting || peer.written < peer.frame.len() || !receive(peer) {
                continue;
            }
            peer.waiting = false;
            let done = Instant::now();
            if done >= begin && done < end {
                seen.halves[usize::from(done >= middle)] += 1;
                peer.inside += 1;
            }
            if peer.sent >= begin && peer.sent < end {
                seen.latency.add(done - peer.sent);
            }
            if done >= end {
                continue;
            }
            if period.is_none() {
                start(peer, &poll, token, done);
            } else if let Some(time) = peer.owed.pop_front() {
                start(peer, &poll, token, time);
            }
        }
    }
    seen.busy = (after.unwrap() - before.unwrap()) / options.window.as_secs_f64();
    seen.fewest = peers
        .iter()
        .map(|peer| peer.inside)
        .min()
        .unwrap_or(u64::MAX);
    seen.most = peers.iter().map(|peer| peer.inside).max().unwrap_or(0);
    seen
}

fn say(line: &str) {
    println!("{line}");
    io::stdout().flush().unwrap();
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [address, connections, payload, load, warm, window, threads] = &args[..] else {
        panic!("usage: ADDRESS CONNECTIONS PAYLOAD closed|RATE WARM_MS WINDOW_MS THREADS");
    };
    let millis = |text: &String| Duration::from_millis(text.parse().unwrap());
    let options = Options {
        address: address.clone(),
        connections: connections.parse().unwrap(),
        payload: payload.parse().unwrap(),
        rate: if load == "closed" {
            0.0
        } else {
            load.parse().unwrap()
        },
        warm: millis(warm),
        window: millis(window),
        threads: threads.parse().unwrap(),
    };
    assert!(options.payload >= 16, "a frame has room for its number");
    assert!(options.threads > 0 && options.connections > 0);
    let ready = Arc::new(Barrier::new(options.threads + 1));
    let threads: Vec<_> = (0..options.threads)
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
    let (mut latency, mut lag, mut halves) = (Histogram::new(), Histogram::new(), [0; 2]);
    let (mut fewest, mut most, mut busy) = (u64::MAX, 0, Vec::new());
    for thread in threads {
        let seen = thread.join().unwrap();
        latency.merge(&seen.latency);
        lag.merge(&seen.lag);
        (halves[0], halves[1]) = (halves[0] + seen.halves[0], halves[1] + seen.halves[1]);
        (fewest, most) = (fewest.min(seen.fewest), most.max(seen.most));
        busy.push(format!("{:.3}", seen.busy));
    }
    println!("replies {} {fewest} {most}", halves[0] + halves[1]);
    println!("halves {} {}", halves[0], halves[1]);
    for (name, times) in [("latency", &latency), ("lag", &lag)] {
        let at = [0.5, 0.99, 0.999, 1.0 - 1e-9].map(|f| format!("{:.1}", times.percentile(f)));
        println!("{name} {} {}", times.total(), at.join(" "));
    }
    println!("busy {}", busy.join(" "));
    say("done");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_within_one_percent() {
        let mut times = Histogram::new();
        for micros in 1..=100_000 {
            times.add(Duration::from_micros(micros));
        }
        for (fraction, wanted) in [(0.5, 50_000.0), (0.99, 99_000.0), (0.999, 99_900.0)] {
            let got = times.percentile(fraction);
            assert!(
                (got / wanted - 1.0).abs() < 0.01,
                "{got} instead of {wanted}"
            );
        }
        assert_eq!(times.total(), 100_000);
        assert_eq!(Histogram::new().percentile(0.5), 0.0);
        for nanos in [1, 127, 128, 255, 256, 1_000, u64::MAX / 2] {
            let mut one = Histogram::new();
            one.add(Duration::from_nanos(nanos));
            let got = one.percentile(0.5) * 1000.0;
            assert!(
                (got / nanos as f64 - 1.0).abs() < 0.51 / nanos.min(64) as f64,
                "{got} for {nanos}"
            );
        }
    }
}
