//! Load generator for the echo servers of perf/baseline, for many workers.
//!
//!     multicore_client ADDRESS CONNECTIONS PAYLOAD closed|RATE|LOW-HIGH|rest-burst WARM_MS WINDOW_MS THREADS
//!
//! It follows the protocol of defaults_client: it prints `connected`, waits
//! for `go`, and prints `begin` and `end` around the window. Each thread has its
//! own poll and its own connections and uses no runtime, because the client has
//! to answer faster than the server that it measures.
//!
//! Every frame carries a sequence number that the reply must repeat. A paced
//! request that could not be sent on time because the reply before it was late is
//! measured from its scheduled time. If only the client was late, the request is
//! measured from its real start, and the delay is reported as lag. Paced replies
//! belong to their real launch window, including those received during drain.
//! Closed-loop throughput still counts completions within the window.
//!
//! LOW-HIGH are two rates in turn, 50 ms each, starting with the low one.
//! rest-burst schedules eight simultaneous requests every 100 ms; burst-5000
//! schedules five every millisecond without changing the legacy burst client.
//! capacity-private and capacity-reuse are closed loops for the 16 KiB screen.
//!
//! `arrivals COUNT SHARE` says how the requests of the window really arrived: the part that was
//! sent less than 25 us after the one before, over all connections. Single requests are near 0,
//! bursts near 1. Above 30,000 requests/s single requests come as close as that, too.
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
/// How long each rate of a changing load lasts.
const PHASE: Duration = Duration::from_millis(50);

/// Requests this close to the one before arrive together. The client of the baseline has the same limit.
const TOGETHER: Duration = Duration::from_micros(25);

/// The part of the requests that were sent close to the one before.
fn together(sent: &mut [Instant]) -> f64 {
    sent.sort_unstable();
    let close = |pair: &&[Instant]| pair[1] - pair[0] < TOGETHER;
    sent.windows(2).filter(close).count() as f64 / sent.len().max(1) as f64
}

/// The times of paced requests, counted over all connections.
#[derive(Clone, Copy)]
enum Schedule {
    /// Requests in a phase of each rate.
    Paced([u64; 2]),
    Burst {
        requests: u64,
        millis: u64,
    },
}
impl Schedule {
    fn parse(load: &str) -> Self {
        match load {
            "rest-burst" => {
                return Self::Burst {
                    requests: 8,
                    millis: 100,
                }
            }
            "burst-5000" => {
                return Self::Burst {
                    requests: 5,
                    millis: 1,
                }
            }
            _ => {}
        }
        let (low, high) = load.split_once('-').unwrap_or((load, load));
        let phases = [low, high].map(|rate| {
            let requests = rate.parse::<u64>().unwrap() * PHASE.as_millis() as u64;
            // The first request of a phase is then due exactly when the phase begins.
            assert!(
                requests > 0 && requests.is_multiple_of(1000),
                "whole requests in a phase"
            );
            requests / 1000
        });
        Self::Paced(phases)
    }
    /// When a request is due, from the start of the load.
    fn due(&self, number: u64) -> Duration {
        let (low, high) = match *self {
            Self::Paced([low, high]) => (low, high),
            Self::Burst { requests, millis } => {
                return Duration::from_millis(number / requests * millis)
            }
        };
        let (rounds, rest) = (number / (low + high), number % (low + high));
        let (before, index, requests) = if rest < low {
            (0, rest, low)
        } else {
            (1, rest - low, high)
        };
        let phase = PHASE.as_nanos() as u64;
        Duration::from_nanos((rounds * 2 + before) * phase + index * phase / requests)
    }
}

#[derive(Clone)]
struct Options {
    address: String,
    connections: usize,
    payload: usize,
    /// None is a closed loop.
    schedule: Option<Schedule>,
    capacity: bool,
    reuse: bool,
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
    /// The middle of a bucket, in microseconds.
    fn middle(index: usize) -> f64 {
        // The first two octaves share the unshifted buckets.
        let shift = (index >> Self::BITS).saturating_sub(1) as u32;
        let base = (index - ((shift as usize) << Self::BITS)) as u64;
        ((base << shift) + (1 << shift) / 2) as f64 / 1000.0
    }
    fn mean(&self) -> f64 {
        let times = self.0.iter().enumerate().filter(|(_, &count)| count > 0);
        let sum: f64 = times
            .map(|(at, &count)| Self::middle(at) * count as f64)
            .sum();
        sum / self.total().max(1) as f64
    }
    /// Microseconds, the middle of the bucket.
    fn percentile(&self, fraction: f64) -> f64 {
        let mut left = (self.total() as f64 * fraction) as u64;
        for (index, &count) in self.0.iter().enumerate() {
            if left < count {
                return Self::middle(index);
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
    /// The real time of each request in the window.
    sent: Vec<Instant>,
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
    latency_from: Instant,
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

fn start(peer: &mut Peer, poll: &Poll, id: usize, sent: Instant, from: Instant) {
    peer.sequence += 1;
    peer.frame[8..16].copy_from_slice(&peer.sequence.to_le_bytes());
    (peer.written, peer.read, peer.waiting) = (0, 0, true);
    peer.sent = sent;
    peer.latency_from = from;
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
        latency_from: Instant::now(),
        owed: VecDeque::new(),
        inside: 0,
    }
}

fn cpu_time() -> f64 {
    let time = clock_gettime(ClockId::ThreadCPUTime);
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

fn reply_half(
    paced: bool,
    sent: Instant,
    done: Instant,
    window: &std::ops::Range<Instant>,
) -> Option<usize> {
    let at = if paced { sent } else { done };
    let middle = window.start + (window.end - window.start) / 2;
    window.contains(&at).then_some(usize::from(at >= middle))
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
    let end = begin + options.window;
    let mut seen = Seen {
        halves: [0; 2],
        fewest: 0,
        most: 0,
        latency: Histogram::new(),
        lag: Histogram::new(),
        sent: Vec::new(),
        busy: 0.0,
    };
    // The connections take turns, so each thread knows the numbers of its requests.
    let due = |turn: usize| {
        let number = turn / ids.len() * options.connections + ids[turn % ids.len()];
        zero + options.schedule.unwrap().due(number as u64)
    };
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    let mut trace = std::env::var_os("QUOTA_TRACE_DIR").map(|dir| (dir, Vec::new()));
    let mut turn = 0;
    let inside = |time: Instant| time >= begin && time < end;
    if options.schedule.is_none() {
        for (token, peer) in peers.iter_mut().enumerate() {
            let sent = Instant::now();
            start(peer, &poll, token, sent, sent);
        }
    }
    let mut hot = options.reuse.then(|| vec![0; options.payload]);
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
        if options.schedule.is_some() && now < end && !ids.is_empty() {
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
                    if inside(sent) {
                        seen.sent.push(sent);
                    }
                    start(peer, &poll, token, sent, sent);
                }
                turn += 1;
            }
            // It has cores of its own and never sleeps. An idle virtual CPU can wake up much later
            // than asked, and that would count as latency of the server.
            timeout = Some(Duration::ZERO);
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
            if !peer.waiting || peer.written < peer.frame.len() {
                continue;
            }
            // A partial read or write keeps its buffer until the next event.
            if peer.read == 0 {
                if let Some(frame) = &mut hot {
                    std::mem::swap(frame, &mut peer.frame);
                }
            }
            if !receive(peer) {
                continue;
            }
            if options.capacity && peer.sequence % 256 == 1 {
                // Byte zero belongs to the server. receive checked the sequence.
                assert_eq!(&peer.frame[1..8], &[0; 7]);
                assert!(peer.frame[16..].iter().all(|&byte| byte == 0));
            }
            peer.waiting = false;
            let done = Instant::now();
            if let Some(half) =
                reply_half(options.schedule.is_some(), peer.sent, done, &(begin..end))
            {
                seen.halves[half] += 1;
                peer.inside += 1;
            }
            if peer.sent >= begin && peer.sent < end {
                let latency = done - peer.latency_from;
                seen.latency.add(latency);
                #[cfg(all(target_os = "linux", feature = "quota-trace"))]
                if let Some((_, records)) = &mut trace {
                    let time = clock_gettime(ClockId::Monotonic);
                    let ns = time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64;
                    records.push((peer.sequence, ns, latency.as_nanos()));
                }
            }
            if done >= end {
                continue;
            }
            let from = if options.schedule.is_none() {
                Some(done)
            } else {
                peer.owed.pop_front()
            };
            if let Some(from) = from {
                if inside(done) {
                    seen.sent.push(done);
                }
                start(peer, &poll, token, done, from);
                if peer.written == peer.frame.len() {
                    if let Some(frame) = &mut hot {
                        std::mem::swap(frame, &mut peer.frame);
                    }
                }
            }
        }
    }
    #[cfg(all(target_os = "linux", feature = "quota-trace"))]
    if let Some((dir, records)) = trace {
        let path = std::path::PathBuf::from(dir).join(format!("client-{index}.tsv"));
        let mut out = io::BufWriter::new(std::fs::File::create(path).unwrap());
        for (sequence, ns, latency) in records {
            writeln!(out, "{sequence}\t{ns}\t{latency}").unwrap();
        }
        out.flush().unwrap();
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
        panic!("usage: ADDRESS CONNECTIONS PAYLOAD closed|RATE|LOW-HIGH|rest-burst WARM_MS WINDOW_MS THREADS");
    };
    let millis = |text: &String| Duration::from_millis(text.parse().unwrap());
    let capacity = matches!(load.as_str(), "capacity-private" | "capacity-reuse");
    let options = Options {
        address: address.clone(),
        connections: connections.parse().unwrap(),
        payload: payload.parse().unwrap(),
        schedule: (!capacity && load != "closed").then(|| Schedule::parse(load)),
        capacity,
        reuse: load == "capacity-reuse",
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
    let mut sent = Vec::new();
    for thread in threads {
        let seen = thread.join().unwrap();
        latency.merge(&seen.latency);
        lag.merge(&seen.lag);
        sent.extend(seen.sent);
        (halves[0], halves[1]) = (halves[0] + seen.halves[0], halves[1] + seen.halves[1]);
        (fewest, most) = (fewest.min(seen.fewest), most.max(seen.most));
        busy.push(if capacity {
            seen.busy.to_string()
        } else {
            format!("{:.3}", seen.busy)
        });
    }
    if options.schedule.is_some() {
        assert_eq!(halves[0] + halves[1], sent.len() as u64);
        assert_eq!(latency.total(), sent.len() as u64);
    }
    println!("replies {} {fewest} {most}", halves[0] + halves[1]);
    println!("halves {} {}", halves[0], halves[1]);
    for (name, times) in [("latency", &latency), ("lag", &lag)] {
        let at = [0.5, 0.99, 0.999, 1.0 - 1e-9].map(|f| format!("{:.1}", times.percentile(f)));
        println!("{name} {} {}", times.total(), at.join(" "));
    }
    println!(
        "average {:.1} {:.1}",
        latency.mean(),
        latency.percentile(0.9)
    );
    println!("arrivals {} {:.3}", sent.len(), together(&mut sent));
    println!("busy {}", busy.join(" "));
    say("done");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paced_replies_follow_launch_through_drain() {
        let zero = Instant::now();
        let at = |n| zero + Duration::from_micros(n);
        let window = at(10)..at(20);
        let bin = |paced, send, done| reply_half(paced, at(send), at(done), &window);
        assert_eq!(bin(true, 9, 11), None);
        assert_eq!(bin(true, 10, 16), Some(0));
        assert_eq!(bin(true, 15, 21), Some(1));
        assert_eq!(bin(true, 20, 21), None);
        assert_eq!(bin(false, 9, 11), Some(0));
        assert_eq!(bin(false, 15, 21), None);
    }

    #[test]
    fn arrivals_tell_bursts_from_single_requests() {
        let zero = Instant::now();
        let share = |mut times: Vec<u64>| {
            times.reverse();
            let mut sent: Vec<_> = times
                .iter()
                .map(|&micros| zero + Duration::from_micros(micros))
                .collect();
            together(&mut sent)
        };
        for period in [200, 50] {
            assert_eq!(share((0..1000).map(|n| n * period).collect()), 0.0);
        }
        // Five requests at once in each millisecond.
        let bursts = (0..1000).map(|n| n / 5 * 1000 + n % 5).collect();
        assert_eq!(share(bursts), 0.8);
        assert_eq!(share(Vec::new()), 0.0);
    }

    #[test]
    fn the_next_request_follows_from_the_phase_of_the_last() {
        for (load, low, high) in [("5000-960000", 5_000, 960_000), ("20000", 20_000, 20_000)] {
            let schedule = Schedule::parse(load);
            let mut wanted = 0u64;
            for number in 0..200_000 {
                let got = schedule.due(number).as_nanos() as u64;
                // Adding up periods of whole nanoseconds loses up to one for each request of a phase.
                assert!(
                    wanted.abs_diff(got) <= 1,
                    "{number}: {got} instead of {wanted}"
                );
                let rate = if got / 50_000_000 % 2 == 0 { low } else { high };
                wanted = got + 1_000_000_000 / rate;
            }
        }
    }

    #[test]
    fn groups_share_each_burst_start() {
        for (load, width, millis) in [("rest-burst", 8, 100), ("burst-5000", 5, 1)] {
            let schedule = Schedule::parse(load);
            for n in 0..32 {
                assert_eq!(schedule.due(n), Duration::from_millis(millis * (n / width)));
            }
        }
    }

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
        assert!((times.mean() / 50_000.5 - 1.0).abs() < 0.01);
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
