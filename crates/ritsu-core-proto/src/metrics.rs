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
    "lookout_locks",
    "lookout_signals",
    "lookout_looks",
    "lookout_finds",
    "lookout_retries",
    "lookout_rests",
    #[cfg(feature = "few-cpus")]
    "sweeps",
    #[cfg(feature = "replacement-candidate")]
    "kernel_entries",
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
pub(crate) struct Registration(std::marker::PhantomData<*mut ()>);
pub(crate) fn register(worker: usize) -> Registration {
    #[cfg(feature = "metric-times")]
    if worker != usize::MAX {
        timing::resume();
    }
    LOCAL.with(|local| {
        let block = local.get_or_init(|| {
            Arc::new(Block(
                [const { AtomicU64::new(0) }; N],
                worker,
                #[cfg(feature = "metric-times")]
                [const { AtomicU64::new(0) }; 64],
            ))
        });
        REGISTRY.lock().unwrap().live.push(block.clone());
    });
    Registration(std::marker::PhantomData)
}
impl Drop for Registration {
    fn drop(&mut self) {
        #[cfg(feature = "metric-times")]
        timing::pause();
        LOCAL.with(|local| {
            let block = local.get().unwrap();
            let mut registry = REGISTRY.lock().unwrap();
            registry.live.retain(|item| !Arc::ptr_eq(block, item));
            block.sum(&mut registry.retired);
        });
    }
}
pub(crate) fn add(index: usize, by: u64) {
    LOCAL.with(|local| {
        if let Some(block) = local.get() {
            block.add(index, by)
        }
    });
}
#[cfg(all(
    feature = "replacement-candidate",
    target_os = "linux",
    not(ritsu_model)
))]
pub(crate) fn kernel_entry() {
    add(N - 1, 1);
}
pub(crate) fn lookout_timers(count: usize) {
    LOCAL.with(|local| {
        if let Some(block) = local.get().filter(|block| block.1 == usize::MAX) {
            block.add(44, count as u64);
        }
    });
}
/// Unstable process totals, including workers that have exited. Values wrap.
pub fn counts() -> [(&'static str, u64); N] {
    let registry = REGISTRY.lock().unwrap();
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
    /// Took a turn sample.
    Look = 69 - 42,
    /// Saw waiting work beside a matching turn.
    Find,
    /// Saw waiting work beside a changed turn.
    Retry,
    /// Entered indefinite rest.
    Rest,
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
#[path = "metrics/word.rs"]
mod sample_word;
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
                let route = sample_word::route(PREVIOUS.get(), self.publisher.load(Relaxed), delay);
                (start, route)
            })
        }
    }
    // A slot is one atomic word so that even an overwrite cannot tear a pair.
    pub(crate) fn end_turn(started: Option<(u64, u64)>) {
        if let Some((start, pair)) = started {
            let ns = now().saturating_sub(start);
            add(55 + bucket(ns), 1);
            add(23, ns);
            LOCAL.with(|local| {
                let block = local.get().unwrap();
                let at = NEXT.get();
                block.2[at].store(sample_word::complete(pair, ns), Relaxed);
                NEXT.set((at + 1) % block.2.len());
            });
        }
    }
    /// Unstable last 64 sampled turns per live worker, unordered. Each row is
    /// [previous worker, publisher, polling worker, runnable us, poll us]. Worker
    /// numbers start at one, zero means absent. Durations saturate at 2^24-1.
    pub fn turns() -> Vec<[u64; 5]> {
        let registry = REGISTRY.lock().unwrap();
        let mut rows = Vec::new();
        for block in &registry.live {
            for slot in &block.2 {
                let pair = slot.load(Relaxed);
                if pair != 0 {
                    let [previous, publisher, runnable, poll] = sample_word::fields(pair);
                    rows.push([previous, publisher, block.1 as u64 + 1, runnable, poll]);
                }
            }
        }
        rows
    }
    #[cfg(all(test, feature = "test-clock"))]
    pub(super) fn check_pair() {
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
            assert!(turns().contains(&[3, 2, 1, 16, 65]));
        });
    }
    #[test]
    fn full_sample_fields_do_not_carry() {
        let route = sample_word::route(u64::MAX, 64, u64::MAX);
        let row = sample_word::complete(route, u64::MAX);
        assert_eq!(row >> 62, 2);
        assert_eq!(sample_word::fields(row), [127, 64, 0xff_ffff, 0xff_ffff]);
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
    let (tx, rx) = std::sync::mpsc::channel();
    for _ in 0..4 {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let guard = register(0);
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
            fetched(0, 8);
            fetched(8, 8);
            for action in [
                Lookout::Wake,
                Lookout::Events,
                Lookout::Timers,
                Lookout::Work,
                Lookout::Replaced,
                Lookout::Look,
                Lookout::Find,
                Lookout::Retry,
                Lookout::Rest,
            ] {
                action.record();
            }
            #[cfg(all(feature = "metric-times", feature = "test-clock"))]
            timing::check_pair();
            drop(guard);
            tx.send(()).unwrap();
        });
    }
    for _ in 0..4 {
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    }
    let all = counts();
    assert_eq!(all[20], ("polls", 40000));
    assert_eq!(all[21], ("migrations", 39996));
    assert_eq!(all[26], ("sleep_work", 28));
    assert_eq!(all[24], ("sleep_event", 4));
    assert_eq!(
        &all[69..73],
        &[
            ("lookout_looks", 4),
            ("lookout_finds", 4),
            ("lookout_retries", 4),
            ("lookout_rests", 4),
        ]
    );
    assert_eq!(all[25], ("sleep_timer", 4));
    assert_eq!(all[27], ("sleep_look", 4));
    assert!(all[28..47].iter().all(|pair| pair.1 == 4));
    assert_eq!(all[63], ("fetches", 8));
    assert_eq!(all[64], ("fetch_empty", 4));
    assert_eq!(all[65], ("fetch_full", 4));
    #[cfg(all(feature = "metric-times", feature = "test-clock"))]
    {
        assert_eq!(all[49], ("runnable_us_16", 4));
        assert_eq!(all[59], ("poll_us_256", 4));
        assert_eq!(all[23], ("sample_poll_ns", 260000));
    }
}
