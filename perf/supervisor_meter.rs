//! Only compiled inside a disposable diagnostic build of ritsu.
use rustix::time::{clock_gettime, ClockId};
use std::{
    future::{poll_fn, Future},
    pin::pin,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    task::{Context, Wake, Waker},
};

const N: usize = 9;
static CALLS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

fn cpu() -> u64 {
    let t = clock_gettime(ClockId::ThreadCPUTime);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

pub fn measure<T>(index: usize, f: impl FnOnce() -> T) -> T {
    let start = cpu();
    let value = f();
    let elapsed = cpu() - start;
    CALLS[index].fetch_add(1, Relaxed);
    NS[index].fetch_add(elapsed, Relaxed);
    value
}

pub async fn timed<F: Future>(index: usize, task: F) -> F::Output {
    let mut task = pin!(task);
    poll_fn(|cx| measure(index, || task.as_mut().poll(cx))).await
}

struct Signal(Waker);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        measure(1, || self.0.wake_by_ref());
    }
}

pub async fn root<F: Future>(task: F) -> F::Output {
    let mut task = pin!(task);
    let mut signal = None;
    poll_fn(|cx| {
        let waker = signal.get_or_insert_with(|| Waker::from(Arc::new(Signal(cx.waker().clone()))));
        measure(8, || ());
        measure(0, || task.as_mut().poll(&mut Context::from_waker(waker)))
    })
    .await
}

pub fn report() -> String {
    (0..N)
        .map(|i| format!("{}:{}", CALLS[i].load(Relaxed), NS[i].load(Relaxed)))
        .collect::<Vec<_>>()
        .join(",")
}
