//! Timer storage: the ordered map used by ritsu::io against TimingWheel, and
//! whole ritsu timers for scale. Variants alternate within every round.
//!
//! Deadlines spread over one minute. The wheel uses 1 ms ticks and enough
//! buckets for that minute. Both stores jump between deadlines in `sweep`.
//! Set RITSU_TIMER_LONG to span sixteen minutes with the same wheel size.
#![forbid(unsafe_code)]
use ritsu::time::Timer;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    collections::BTreeMap,
    future::Future,
    hint::black_box,
    num::NonZeroUsize,
    pin::Pin,
    task::{Context, Waker},
    time::{Duration, Instant},
};
use verus_memory::{Key, TimingWheel};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const HORIZON_MS: u64 = if option_env!("RITSU_TIMER_LONG").is_some() {
    960_000
} else {
    60_000
};
const WIDTH: usize = 65_536;
const ROUNDS: usize = 20;

/// A fixed shuffle of deadlines, different for each salt.
fn offset(i: usize, salt: u64) -> u64 {
    let mut x = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xD1B5);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x ^ (x >> 31)) % HORIZON_MS + 1
}

trait Store {
    type Handle;
    fn insert(&mut self, after_ms: u64) -> Self::Handle;
    fn cancel(&mut self, handle: Self::Handle);
    /// Move past every deadline, in one step or visiting each one.
    fn expire(&mut self, sweep: bool) -> usize;
}

struct Tree {
    now: Instant,
    serial: u64,
    queue: BTreeMap<(Instant, u64), Waker>,
}
impl Tree {
    fn new() -> Self {
        Self {
            now: Instant::now(),
            serial: 0,
            queue: BTreeMap::new(),
        }
    }
}
impl Store for Tree {
    type Handle = (Instant, u64);
    fn insert(&mut self, after_ms: u64) -> Self::Handle {
        self.serial += 1;
        let key = (self.now + Duration::from_millis(after_ms), self.serial);
        self.queue.insert(key, Waker::noop().clone());
        key
    }
    fn cancel(&mut self, key: Self::Handle) {
        black_box(self.queue.remove(&key).unwrap());
    }
    fn expire(&mut self, sweep: bool) -> usize {
        let end = self.now + Duration::from_millis(HORIZON_MS);
        let mut fired = 0;
        while let Some((&key, _)) = self.queue.first_key_value() {
            let now = if sweep { key.0 } else { end };
            // The timer thread removes one entry for each lock acquisition.
            while let Some((&key, _)) = self.queue.first_key_value() {
                if key.0 > now {
                    break;
                }
                black_box(self.queue.remove(&key).unwrap());
                fired += 1;
            }
        }
        self.now = end;
        fired
    }
}

struct Wheel {
    epoch: Instant,
    now: Instant,
    queue: TimingWheel<Waker>,
}
impl Wheel {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            epoch: now,
            now,
            queue: TimingWheel::new(0, NonZeroUsize::new(WIDTH).unwrap()),
        }
    }
}
impl Store for Wheel {
    type Handle = Key;
    fn insert(&mut self, after_ms: u64) -> Key {
        // Include the conversion that Instant deadlines would need.
        let due = self.now + Duration::from_millis(after_ms);
        let tick = (due - self.epoch).as_nanos().div_ceil(1_000_000) as u64;
        self.queue
            .insert_extended(tick, Waker::noop().clone())
            .unwrap()
    }
    fn cancel(&mut self, key: Key) {
        black_box(self.queue.cancel(key).unwrap());
    }
    fn expire(&mut self, sweep: bool) -> usize {
        let start = self.queue.now();
        let end = start + HORIZON_MS;
        let mut fired = 0;
        if sweep {
            while let Some(tick) = self.queue.next_deadline() {
                fired += black_box(self.queue.advance(tick)).len();
            }
            assert!(self.queue.advance(end).is_empty());
        } else {
            fired = black_box(self.queue.advance(end)).len();
        }
        self.now += Duration::from_millis(HORIZON_MS);
        fired
    }
}

fn report(engine: &str, round: usize, count: usize, phase: &str, total: Duration, batches: usize) {
    let ns = total.as_nanos() as f64 / (count * batches) as f64;
    println!("{engine},{round},{count},{phase},{ns:.1}");
}

fn storage<S: Store>(engine: &str, round: usize, count: usize, batches: usize, mut store: S) {
    let mut times = [Duration::ZERO; 5];
    let mut handles = Vec::with_capacity(count);
    for _ in 0..batches {
        let start = Instant::now();
        handles.extend((0..count).map(|i| store.insert(offset(i, 1))));
        times[0] += start.elapsed();

        let start = Instant::now();
        let mut fresh = Vec::with_capacity(count);
        for (i, handle) in handles.drain(..).enumerate() {
            store.cancel(handle);
            fresh.push(store.insert(offset(i, 2)));
        }
        times[1] += start.elapsed();

        let start = Instant::now();
        for handle in fresh {
            store.cancel(handle);
        }
        times[2] += start.elapsed();

        for (slot, sweep) in [(3, false), (4, true)] {
            for i in 0..count {
                store.insert(offset(i, 3));
            }
            let start = Instant::now();
            assert_eq!(store.expire(sweep), count);
            times[slot] += start.elapsed();
        }
    }
    for (phase, time) in ["register", "reset", "cancel", "burst", "sweep"]
        .into_iter()
        .zip(times)
    {
        report(engine, round, count, phase, time, batches);
    }
}

/// The same operations through the public timer, including its locks.
fn timers(round: usize, count: usize, batches: usize) {
    let mut times = [Duration::ZERO; 3];
    let mut cx = Context::from_waker(Waker::noop());
    let base = Instant::now() + Duration::from_secs(3600);
    let due = |i, salt| base + Duration::from_millis(offset(i, salt));
    for _ in 0..batches {
        let mut all = Vec::with_capacity(count);
        let start = Instant::now();
        for i in 0..count {
            let mut timer = Timer::at(due(i, 1));
            assert!(Pin::new(&mut timer).poll(&mut cx).is_pending());
            all.push(timer);
        }
        times[0] += start.elapsed();
        let start = Instant::now();
        for (i, timer) in all.iter_mut().enumerate() {
            timer.set_at(due(i, 2));
            assert!(Pin::new(timer).poll(&mut cx).is_pending());
        }
        times[1] += start.elapsed();
        let start = Instant::now();
        drop(all);
        times[2] += start.elapsed();
    }
    for (phase, time) in ["register", "reset", "cancel"].into_iter().zip(times) {
        report("timer", round, count, phase, time, batches);
    }
}

fn memory(count: usize) {
    fn held<S: Store>(make: impl FnOnce() -> S, count: usize) -> usize {
        let region = Region::new(GLOBAL);
        let mut store = make();
        for i in 0..count {
            store.insert(offset(i, 1));
        }
        let change = region.change();
        black_box(store.expire(false));
        change.bytes_allocated - change.bytes_deallocated
    }
    eprintln!(
        "{count} timers hold {} bytes in the tree and {} in the wheel",
        held(Tree::new, count),
        held(Wheel::new, count)
    );
}

fn main() {
    println!("engine,round,count,phase,ns_per_timer");
    for (count, batches) in [(1_000, 50), (100_000, 1)] {
        memory(count);
        // Round 0 is warmup.
        for round in 0..=ROUNDS {
            for i in 0..3 {
                match (round + i) % 3 {
                    0 => storage("tree", round, count, batches, Tree::new()),
                    1 => storage("wheel", round, count, batches, Wheel::new()),
                    _ => timers(round, count, batches),
                }
            }
        }
    }
}
