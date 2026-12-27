//! How long the lock of the timers is held, for the rule in `docs/task-core-prototype.md`.
//!
//!     cargo run --release -p ritsu-core-proto --example timer_locks
//!
//! The operations are those of `alarm` and `cancel` in `driver.rs`.
use std::{
    collections::BTreeMap,
    hint::black_box,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Barrier, Mutex,
    },
    task::Waker,
    thread,
    time::{Duration, Instant},
};

const OTHERS: usize = 100_000;
const TIMEOUT: Duration = Duration::from_secs(30);
const ROUNDS: usize = 200_000;

type Key = (Instant, u64);

#[derive(Default)]
struct Store {
    timers: Mutex<(BTreeMap<Key, Waker>, u64)>,
    timed: AtomicUsize,
    used: AtomicUsize,
}
impl Store {
    fn add(&self, due: Instant) -> Key {
        let mut timers = self.timers.lock().unwrap();
        timers.1 += 1;
        let key = (due, timers.1);
        black_box(
            timers
                .0
                .first_key_value()
                .is_none_or(|(first, _)| *first > key),
        );
        timers.0.insert(key, Waker::noop().clone());
        self.timed.fetch_add(1, SeqCst);
        self.used.fetch_add(1, SeqCst);
        key
    }

    fn cancel(&self, key: Key) {
        let removed = self.timers.lock().unwrap().0.remove(&key);
        assert!(removed.is_some());
        self.timed.fetch_sub(1, SeqCst);
        self.used.fetch_sub(1, SeqCst);
    }

    /// The same without the work under the lock.
    fn nothing(&self, key: Key) -> Key {
        for _ in 0..2 {
            black_box(self.timers.lock().unwrap().1);
        }
        self.timed.fetch_sub(1, SeqCst);
        self.used.fetch_sub(1, SeqCst);
        self.timed.fetch_add(1, SeqCst);
        self.used.fetch_add(1, SeqCst);
        key
    }
}

/// Connections whose last request was some time ago, so the oldest ends first.
fn connections(store: &Store, count: usize) -> Vec<Key> {
    let now = Instant::now();
    let step = TIMEOUT / count as u32;
    let mut keys: Vec<_> = (1..=count)
        .map(|n| store.add(now + step * n as u32))
        .collect();
    let mut seed = 1;
    for at in (1..count).rev() {
        keys.swap(at, random(&mut seed) % (at + 1));
    }
    keys
}

fn random(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed as usize >> 1
}

/// Nanoseconds for a request of each of `ROUNDS` random connections.
fn requests(keys: &mut [Key], seed: u64, mut request: impl FnMut(Key, Instant) -> Key) -> f64 {
    let mut seed = seed;
    let begin = Instant::now();
    for _ in 0..ROUNDS {
        let at = random(&mut seed) % keys.len();
        // The clock is read for each timeout, but not under the lock.
        keys[at] = request(keys[at], Instant::now() + TIMEOUT);
    }
    begin.elapsed().as_secs_f64() * 1e9 / ROUNDS as f64
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn main() {
    let store = Store::default();
    let mut keys = connections(&store, OTHERS);
    let (mut with, mut without) = (Vec::new(), Vec::new());
    for round in 0..11 {
        // One request cancels its old timer and adds a new one.
        with.push(requests(&mut keys, round + 1, |old, due| {
            store.cancel(old);
            store.add(due)
        }));
        without.push(requests(&mut keys, round + 1, |old, _| store.nothing(old)));
    }
    let (with, without) = (median(with), median(without));
    println!(
        "T, the lock is held for a request: {:.0} ns",
        with - without
    );
    println!("The same work without the timers takes {without:.0} ns");

    println!("| Threads | One lock | One for each thread |\n| ---: | ---: | ---: |");
    for threads in [1, 2, 4, 8] {
        if thread::available_parallelism().is_ok_and(|cpus| cpus.get() < threads) {
            break;
        }
        let run = |stores: usize| {
            let stores: Vec<_> = (0..stores).map(|_| Store::default()).collect();
            let start = Barrier::new(threads);
            let times = thread::scope(|scope| {
                let workers: Vec<_> = (0..threads)
                    .map(|worker| {
                        let store = &stores[worker % stores.len()];
                        let start = &start;
                        scope.spawn(move || {
                            let mut keys = connections(store, OTHERS / threads);
                            start.wait();
                            requests(&mut keys, worker as u64 + 1, |old, due| {
                                store.cancel(old);
                                store.add(due)
                            })
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| worker.join().unwrap())
                    .collect()
            });
            median(times)
        };
        let results: Vec<_> = (0..5).map(|_| (run(1), run(threads))).collect();
        let one = median(results.iter().map(|result| result.0).collect());
        let each = median(results.iter().map(|result| result.1).collect());
        println!("| {threads} | {one:.0} ns | {each:.0} ns |");
    }
    println!("| Threads | A shared counter that each request raises and lowers |\n| ---: | ---: |");
    let counter = AtomicUsize::new(0);
    for threads in [1, 2, 4] {
        let begin = Instant::now();
        thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    for _ in 0..10 * ROUNDS {
                        counter.fetch_add(1, SeqCst);
                        counter.fetch_sub(1, SeqCst);
                    }
                });
            }
        });
        // How long the counter is busy with one request, whoever makes it.
        let nanos = begin.elapsed().as_secs_f64() * 1e9 / (10 * ROUNDS * threads) as f64;
        println!("| {threads} | {nanos:.0} ns |");
    }
    #[cfg(target_os = "linux")]
    println!("E, the event queue for an event: {:.0} ns", events::time());
}

#[cfg(target_os = "linux")]
mod events {
    use rustix::{
        buffer::spare_capacity,
        event::epoll::{self, EventData, EventFlags},
    };
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        time::Instant,
    };

    /// 1,000 connections, of which 64 have a request at each wait.
    pub fn time() -> f64 {
        let queue = epoll::create(epoll::CreateFlags::CLOEXEC).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut pairs: Vec<_> = (0..1000)
            .map(|_| {
                let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
                client.set_nodelay(true).unwrap();
                (client, listener.accept().unwrap().0)
            })
            .collect();
        let flags =
            EventFlags::IN | EventFlags::OUT | EventFlags::PRI | EventFlags::RDHUP | EventFlags::ET;
        for (at, (_, server)) in pairs.iter().enumerate() {
            epoll::add(&queue, server, EventData::new_u64(at as u64), flags).unwrap();
        }
        let mut events = Vec::with_capacity(1000);
        epoll::wait(&queue, spare_capacity(&mut events), None).unwrap();
        let mut times = Vec::new();
        for round in 0..2000 {
            for n in 0..64 {
                pairs[(round * 64 + n * 7) % 1000]
                    .0
                    .write_all(&[1])
                    .unwrap();
            }
            let mut events: Vec<epoll::Event> = Vec::with_capacity(64);
            let begin = Instant::now();
            epoll::wait(&queue, spare_capacity(&mut events), None).unwrap();
            times.push(begin.elapsed().as_secs_f64() * 1e9 / events.len() as f64);
            assert_eq!(events.len(), 64);
            for event in &events {
                let at = event.data.u64() as usize;
                pairs[at].1.read_exact(&mut [0]).unwrap();
            }
        }
        super::median(times)
    }
}
