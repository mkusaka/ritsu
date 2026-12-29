//! Unstable scheduler observations. See `docs/task-core-metrics.md`.

use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc, Mutex,
    },
};

const NAMES: &[&str] = &[
    "calls",
    "moves",
    "handovers",
    "sleeps",
    "looks",
    "relieved",
    "reads",
    "limits",
    "locks",
    "contended",
    "source_locks",
    "sources_contended",
    "batches",
    "shortest",
    "longest",
    "pushes",
    "pushes_contended",
    "pushed",
    "offers",
    "withdraws",
    "polls",
    "migrations",
    "awake_ns",
    "sample_poll_ns",
    "sleep_event",
    "sleep_timer",
    "sleep_work",
    "sleep_look",
    "wake_event",
    "wake_timer",
    "wake_task",
    "wake_spare",
    "wake_look",
    "wake_stop",
    "wake_lookout",
    "empty_event",
    "empty_timer",
    "empty_task",
    "empty_spare",
    "empty_look",
    "empty_stop",
    "empty_lookout",
    "lookout_wakes",
    "lookout_events",
    "lookout_timers",
    "lookout_work",
    "lookout_replaced",
    "runnable_us_1",
    "runnable_us_4",
    "runnable_us_16",
    "runnable_us_64",
    "runnable_us_256",
    "runnable_us_1024",
    "runnable_us_4096",
    "runnable_us_more",
    "poll_us_1",
    "poll_us_4",
    "poll_us_16",
    "poll_us_64",
    "poll_us_256",
    "poll_us_1024",
    "poll_us_4096",
    "poll_us_more",
    "fetches",
    "fetch_empty",
    "fetch_full",
    "fetch_role_miss",
    "search_locks",
    "after_poll_locks",
    "after_poll_moves",
    "help_locks",
    "help_moves",
    "resumed_help_locks",
    "resumed_help_moves",
    "help_requests",
    "lookout_rests",
    "lookout_rearms",
    "queue_entries",
    "outer_alarm_calls",
    "worker_callbacks",
    "direct",
    "cover_locks",
    "original_clones",
];
const N: usize = NAMES.len();
#[repr(align(128))]
struct Block(
    [AtomicU64; N],
    usize,
    #[cfg(feature = "metric-times")] [AtomicU64; 64],
);
impl Block {
    fn add(&self, index: usize, by: u64) {
        let slot = &self.0[index];
        slot.store(slot.load(Relaxed).wrapping_add(by), Relaxed);
    }
    fn sum(&self, totals: &mut [u64; N]) {
        for (total, slot) in totals.iter_mut().zip(&self.0) {
            *total = total.wrapping_add(slot.load(Relaxed));
        }
    }
}
struct Registry {
    live: Vec<Arc<Block>>,
    retired: [u64; N],
}
static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    live: Vec::new(),
    retired: [0; N],
});
thread_local! {
    static LOCAL: std::cell::OnceCell<Arc<Block>> = const { std::cell::OnceCell::new() };
    static LAST: Cell<Option<Wake>> = const {Cell::new(None)};
}
pub(crate) struct Registration<'a>(&'a Mutex<Registry>, std::marker::PhantomData<*mut ()>);
pub(crate) fn register(worker: usize) -> Registration<'static> {
    register_in(&REGISTRY, worker)
}
fn register_in(registry: &Mutex<Registry>, worker: usize) -> Registration<'_> {
    #[cfg(feature = "metric-times")]
    timing::resume();
    LOCAL.with(|local| {
        let block = local.get_or_init(|| {
            Arc::new(Block(
                [const { AtomicU64::new(0) }; N],
                worker,
                #[cfg(feature = "metric-times")]
                [const { AtomicU64::new(0) }; 64],
            ))
        });
        registry.lock().unwrap().live.push(block.clone());
    });
    Registration(registry, std::marker::PhantomData)
}
impl Drop for Registration<'_> {
    fn drop(&mut self) {
        #[cfg(feature = "metric-times")]
        timing::pause();
        LOCAL.with(|local| {
            let block = local.get().unwrap();
            let mut registry = self.0.lock().unwrap();
            registry.live.retain(|item| !Arc::ptr_eq(block, item));
            block.sum(&mut registry.retired);
        });
    }
}
pub(crate) fn add(index: usize, by: u64) {
    LOCAL.with(|local| {
        if let Some(block) = local.get() {
            block.add(index, by)
        } else if index >= 76 {
            // A remote producer can now re-arm the lookout before any worker runs.
            let total = &mut REGISTRY.lock().unwrap().retired[index];
            *total = total.wrapping_add(by);
        }
    });
}
/// Unstable process totals, including workers that have exited. Values wrap.
pub fn counts() -> [(&'static str, u64); N] {
    counts_in(&REGISTRY)
}
fn counts_in(registry: &Mutex<Registry>) -> [(&'static str, u64); N] {
    let registry = registry.lock().unwrap();
    let mut totals = registry.retired;
    for block in &registry.live {
        block.sum(&mut totals);
    }
    std::array::from_fn(|i| (NAMES[i], totals[i]))
}
/// Unstable live worker totals. Worker indices are local to a runtime.
/// The dedicated lookout uses `usize::MAX`. No callbacks run under the registry lock.
pub fn workers() -> Vec<(usize, [(&'static str, u64); N])> {
    REGISTRY
        .lock()
        .unwrap()
        .live
        .iter()
        .map(|block| {
            (
                block.1,
                std::array::from_fn(|i| (NAMES[i], block.0[i].load(Relaxed))),
            )
        })
        .collect()
}

/// Unstable point sample of one runtime. No task or waiter is retained.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sample {
    /// Fewest queued tasks, including pinned tasks.
    pub shortest: usize,
    /// Most queued tasks, including pinned tasks.
    pub longest: usize,
    /// Calls still waiting for a place, excluding grants and cancellations.
    pub waiting: usize,
    /// Calls that joined the line, including those later cancelled.
    pub waits: u64,
    /// Every place appears to belong to a distinct task waiting for another.
    pub all_waiting: bool,
}
impl Sample {
    pub(crate) fn queues(lengths: impl Iterator<Item = usize>) -> Self {
        let (shortest, longest) =
            lengths.fold((usize::MAX, 0), |(lo, hi), n| (lo.min(n), hi.max(n)));
        Self {
            shortest,
            longest,
            ..Self::default()
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Wake {
    Event,
    Timer,
    Task,
    Spare,
    #[allow(dead_code, reason = "reserved for comparison with the worker watcher")]
    Look,
    Stop,
    #[allow(dead_code)] // Reserved until the dedicated lookout is wired.
    Lookout,
}
pub(crate) fn sleep(event: bool, timer: bool, limited: bool) {
    #[cfg(feature = "metric-times")]
    timing::pause();
    if let Some(last) = LAST.take() {
        add(35 + last as usize, 1);
    }
    add(
        if timer {
            25
        } else if event {
            24
        } else if limited {
            27
        } else {
            26
        },
        1,
    );
}
pub(crate) fn wake(reason: Wake) {
    #[cfg(feature = "metric-times")]
    timing::resume();
    add(28 + reason as usize, 1);
    LAST.set(Some(reason));
}
pub(crate) fn useful() {
    LAST.set(None);
}
// A search can try several foreign locks before one succeeds. Count
// entries separately: a successful half-steal may move many at once.
pub(crate) fn search(after_poll: bool, moved: usize) {
    add(67, 1);
    if after_poll {
        add(68, 1);
        add(69, moved as u64);
    }
}
pub(crate) fn help(moved: usize, resumed: bool) {
    add(70, 1);
    add(71, moved as u64);
    if resumed {
        add(72, 1);
        add(73, moved as u64);
    }
}
pub(crate) fn requested() {
    add(74, 1);
}

/// Unstable counters for a dedicated lookout thread, separate from worker polls.
#[derive(Clone, Copy)]
pub enum Lookout {
    /// Returned from waiting.
    Wake,
    /// Helped deliver socket events.
    Events,
    /// Helped deliver timers.
    Timers,
    /// Called a worker for work.
    Work,
    /// Another thread took over.
    Replaced,
}
impl Lookout {
    /// Count this action on the registered thread.
    pub fn record(self) {
        add(42 + self as usize, 1);
    }
}
pub(crate) fn poll(header: &dyn std::any::Any) -> Option<(u64, u64)> {
    let stamp = &header.downcast_ref::<crate::runtime::Header>()?.stamp;
    let worker = LOCAL.with(|local| local.get().map(|block| block.1))?;
    stamp.begin(worker);
    #[cfg(feature = "metric-times")]
    return stamp.start();
    #[cfg(not(feature = "metric-times"))]
    None
}

pub(crate) fn fetched(events: usize, capacity: usize) {
    add(63, 1);
    if events == 0 {
        add(64, 1);
    } else if events >= capacity {
        add(65, 1);
    }
}

#[derive(Default)]
pub(crate) struct Stamp {
    previous: std::sync::atomic::AtomicUsize,
    #[cfg(feature = "metric-times")]
    ready: AtomicU64,
    #[cfg(feature = "metric-times")]
    publisher: AtomicU64,
}
impl Stamp {
    pub(crate) fn begin(&self, worker: usize) {
        useful();
        add(20, 1);
        let old = self.previous.load(Relaxed);
        #[cfg(feature = "metric-times")]
        timing::PREVIOUS.set(old as u64);
        if old != worker + 1 {
            if old != 0 {
                add(21, 1);
            }
            self.previous.store(worker + 1, Relaxed);
        }
    }
}
#[cfg(feature = "metric-times")]
mod timing {
    use super::*;
    thread_local! {
        static AWAKE: Cell<u64> = const {Cell::new(0)};
        static NEXT: Cell<usize> = const {Cell::new(0)};
        pub(super) static PREVIOUS: Cell<u64> = const {Cell::new(0)};
    }
    pub(super) fn resume() {
        AWAKE.set(now());
    }
    pub(super) fn pause() {
        let since = AWAKE.take();
        if since != 0 {
            add(22, now().saturating_sub(since));
        }
    }
    fn now() -> u64 {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = START.get_or_init(crate::sys::time::now);
        #[cfg(all(test, feature = "test-clock"))]
        let instant = crate::time::now();
        #[cfg(not(all(test, feature = "test-clock")))]
        let instant = crate::sys::time::now();
        instant.duration_since(*start).as_nanos() as u64 + 1
    }
    fn bucket(ns: u64) -> usize {
        [1000, 4000, 16000, 64000, 256000, 1024000, 4096000].partition_point(|&limit| limit < ns)
    }
    impl Stamp {
        pub(crate) fn publish(&self) {
            thread_local! {static RNG: Cell<u64> = const {Cell::new(0)};}
            let seed = match RNG.get() {
                0 => now(),
                n => n,
            };
            let next = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            RNG.set(next);
            let ready = if next >> 58 == 0 {
                let publisher =
                    LOCAL.with(|local| local.get().map_or(0, |b| b.1.wrapping_add(1) as u64));
                self.publisher.store(publisher, Relaxed);
                now()
            } else {
                0
            };
            self.ready.store(ready, Relaxed);
        }
        pub(crate) fn start(&self) -> Option<(u64, u64)> {
            let ready = self.ready.load(Relaxed);
            (ready != 0).then(|| {
                let start = now();
                let delay = start.saturating_sub(ready);
                add(47 + bucket(delay), 1);
                let route = PREVIOUS.get() | (self.publisher.load(Relaxed) << 7);
                (start, route | (micros(delay) << 14))
            })
        }
    }
    // A slot is one atomic word so that even an overwrite cannot tear a pair.
    const MASK: u64 = (1 << 24) - 1;
    fn micros(ns: u64) -> u64 {
        (ns / 1000).min(MASK)
    }
    pub(crate) fn end_turn(started: Option<(u64, u64)>) {
        if let Some((start, pair)) = started {
            let ns = now().saturating_sub(start);
            add(55 + bucket(ns), 1);
            add(23, ns);
            LOCAL.with(|local| {
                let block = local.get().unwrap();
                let at = NEXT.get();
                block.2[at].store(1 << 63 | pair | (micros(ns) << 38), Relaxed);
                NEXT.set((at + 1) % block.2.len());
            });
        }
    }
    /// Unstable last 64 sampled turns per live worker, unordered. Each row is
    /// [previous worker, publisher, polling worker, runnable us, poll us]. Worker
    /// numbers start at one, zero means absent. Durations saturate at 2^24-1.
    pub fn turns() -> Vec<[u64; 5]> {
        turns_in(&REGISTRY)
    }
    fn turns_in(registry: &Mutex<Registry>) -> Vec<[u64; 5]> {
        let registry = registry.lock().unwrap();
        let mut rows = Vec::new();
        for block in &registry.live {
            for slot in &block.2 {
                let pair = slot.load(Relaxed);
                if pair != 0 {
                    rows.push([
                        pair & 127,
                        (pair >> 7) & 127,
                        block.1 as u64 + 1,
                        (pair >> 14) & MASK,
                        (pair >> 38) & MASK,
                    ]);
                }
            }
        }
        rows
    }
    #[cfg(all(test, feature = "test-clock"))]
    pub(super) fn check_pair(registry: &Mutex<Registry>) {
        use std::time::Duration;
        let clock = crate::time::TestClock::new();
        clock.enter(|| {
            let stamp = Stamp::default();
            stamp.ready.store(now(), Relaxed);
            stamp.publisher.store(2, Relaxed);
            PREVIOUS.set(3);
            clock.advance(Duration::from_micros(16));
            let measurement = stamp.start();
            clock.advance(Duration::from_micros(65));
            end_turn(measurement);
            assert!(turns_in(registry).contains(&[3, 2, 1, 16, 65]));
        });
    }
    #[test]
    fn boundaries() {
        for (i, limit) in [1000, 4000, 16000, 64000, 256000, 1024000, 4096000]
            .into_iter()
            .enumerate()
        {
            assert_eq!(bucket(limit), i);
            assert_eq!(bucket(limit + 1), i + 1);
        }
    }
}
#[cfg(feature = "metric-times")]
pub(crate) use timing::end_turn;
#[cfg(feature = "metric-times")]
pub use timing::turns;
#[test]
fn observations() {
    let sample = Sample::queues([2, 9, 1, 6].into_iter());
    assert_eq!((sample.shortest, sample.longest), (1, 9));
    // Other unit tests run real workers concurrently, including during this test.
    let registry = Arc::new(Mutex::new(Registry {
        live: Vec::new(),
        retired: [0; N],
    }));
    let (tx, rx) = std::sync::mpsc::channel();
    for _ in 0..4 {
        let registry = registry.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            let guard = register_in(&registry, 0);
            let stamp = Stamp::default();
            for i in 0..10000 {
                stamp.begin(i % 2);
            }
            for reason in [
                Wake::Event,
                Wake::Timer,
                Wake::Task,
                Wake::Spare,
                Wake::Look,
                Wake::Stop,
                Wake::Lookout,
            ] {
                wake(reason);
                sleep(false, false, false);
            }
            sleep(true, false, false);
            sleep(true, true, false);
            sleep(false, false, true);
            search(false, 3);
            search(true, 2);
            search(true, 0);
            requested();
            requested();
            help(2, true);
            help(3, false);
            fetched(0, 8);
            fetched(8, 8);
            for action in [
                Lookout::Wake,
                Lookout::Events,
                Lookout::Timers,
                Lookout::Work,
                Lookout::Replaced,
            ] {
                action.record();
            }
            #[cfg(all(feature = "metric-times", feature = "test-clock"))]
            timing::check_pair(&registry);
            drop(guard);
            tx.send(()).unwrap();
        });
    }
    for _ in 0..4 {
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    }
    let all = counts_in(&registry);
    assert_eq!(all[20], ("polls", 40000));
    assert_eq!(all[21], ("migrations", 39996));
    assert_eq!(all[26], ("sleep_work", 28));
    assert_eq!(all[24], ("sleep_event", 4));
    assert_eq!(all[25], ("sleep_timer", 4));
    assert_eq!(all[27], ("sleep_look", 4));
    assert!(all[28..47].iter().all(|pair| pair.1 == 4));
    assert_eq!(all[63], ("fetches", 8));
    assert_eq!(all[64], ("fetch_empty", 4));
    assert_eq!(all[65], ("fetch_full", 4));
    assert_eq!(
        all[67..],
        [
            ("search_locks", 12),
            ("after_poll_locks", 8),
            ("after_poll_moves", 8),
            ("help_locks", 8),
            ("help_moves", 20),
            ("resumed_help_locks", 4),
            ("resumed_help_moves", 8),
            ("help_requests", 8),
            ("lookout_rests", 0),
            ("lookout_rearms", 0)
        ]
    );
    #[cfg(all(feature = "metric-times", feature = "test-clock"))]
    {
        assert_eq!(all[49], ("runnable_us_16", 4));
        assert_eq!(all[59], ("poll_us_256", 4));
        assert_eq!(all[23], ("sample_poll_ns", 260000));
    }
}
