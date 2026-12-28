//! Unstable scheduler observations. See `docs/task-core-metrics.md`.
#![allow(dead_code)] // Connected to the scheduler in the next change.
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
];
const N: usize = NAMES.len();
#[repr(align(128))]
struct Block([AtomicU64; N]);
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
pub(crate) fn register() -> Registration {
    LOCAL.with(|local| {
        let block = local.get_or_init(|| Arc::new(Block([const { AtomicU64::new(0) }; N])));
        REGISTRY.lock().unwrap().live.push(block.clone());
    });
    Registration(std::marker::PhantomData)
}
impl Drop for Registration {
    fn drop(&mut self) {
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
/// Unstable process totals, including workers that have exited. Values wrap.
pub fn counts() -> [(&'static str, u64); N] {
    let registry = REGISTRY.lock().unwrap();
    let mut totals = registry.retired;
    for block in &registry.live {
        block.sum(&mut totals);
    }
    std::array::from_fn(|i| (NAMES[i], totals[i]))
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
    Lookout,
}
pub(crate) fn sleep(event: bool, timer: bool, limited: bool) {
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
}
impl Lookout {
    /// Count this action on the registered thread.
    pub fn record(self) {
        add(42 + self as usize, 1);
    }
}
#[derive(Default)]
pub(crate) struct Stamp {
    previous: std::sync::atomic::AtomicUsize,
    #[cfg(feature = "metric-times")]
    ready: AtomicU64,
}
impl Stamp {
    pub(crate) fn begin(&self, worker: usize) {
        useful();
        add(20, 1);
        let old = self.previous.load(Relaxed);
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
    pub(crate) fn now() -> u64 {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = START.get_or_init(crate::sys::time::now);
        crate::sys::time::now().duration_since(*start).as_nanos() as u64 + 1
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
            self.ready
                .store(if next >> 58 == 0 { now() } else { 0 }, Relaxed);
        }
        pub(crate) fn start(&self) -> Option<u64> {
            let ready = self.ready.load(Relaxed);
            (ready != 0).then(|| {
                let start = now();
                add(47 + bucket(start.saturating_sub(ready)), 1);
                start
            })
        }
    }
    pub(crate) fn finish(start: u64, end: u64) {
        let ns = end.saturating_sub(start);
        add(55 + bucket(ns), 1);
        add(23, ns);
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
#[allow(unused_imports)]
pub(crate) use timing::{finish, now};
#[test]
fn observations() {
    let sample = Sample::queues([2, 9, 1, 6].into_iter());
    assert_eq!((sample.shortest, sample.longest), (1, 9));
    let (tx, rx) = std::sync::mpsc::channel();
    for _ in 0..4 {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let guard = register();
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
            Lookout::Work.record();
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
    assert_eq!(all[45], ("lookout_work", 4));
    assert!(all[28..42].iter().all(|pair| pair.1 == 4));
}
