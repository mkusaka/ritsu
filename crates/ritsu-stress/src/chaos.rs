//! Cancellation and blocking helpers for the threaded suites.

use crate::Rng;
use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread::Thread,
    time::Duration,
};

/// Poll the future until it completes or was pending `polls` times. None means
/// that it was dropped. The wrapper wakes itself, so it needs no timer.
pub async fn cut<F: Future>(future: F, polls: usize) -> Option<F::Output> {
    let mut future = pin!(future);
    let mut left = polls;
    std::future::poll_fn(move |cx| {
        if let Poll::Ready(value) = future.as_mut().poll(cx) {
            return Poll::Ready(Some(value));
        }
        if left == 0 {
            return Poll::Ready(None);
        }
        left -= 1;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await
}

/// Cancel at a random poll, by a short timeout, or not at all.
pub async fn maybe<F: Future>(rng: &mut Rng, future: F) -> Option<F::Output> {
    match rng.below(4) {
        0 => cut(future, rng.clone().below(4)).await,
        1 => {
            let limit = Duration::from_micros(rng.below(300) as u64);
            ritsu::time::timeout(limit, future).await.ok()
        }
        _ => Some(future.await),
    }
}

/// Yield to other tasks a few times.
pub async fn pause(times: usize) {
    for _ in 0..times {
        ritsu::coop::yield_now().await;
    }
}

struct Unpark(
    Thread,
    #[cfg(feature = "runtime-debug")] ritsu::runtime_debug::Task,
);
impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        #[cfg(feature = "runtime-debug")]
        self.1.wake(|| false);
        self.0.unpark();
    }
}

/// Run a future on this thread without an executor of ritsu.
#[cfg_attr(feature = "runtime-debug", track_caller)]
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let signal = Arc::new(Unpark(
        std::thread::current(),
        #[cfg(feature = "runtime-debug")]
        ritsu::runtime_debug::Task::spawn(),
    ));
    #[cfg(feature = "runtime-debug")]
    let _retire = signal.1.retire_on_drop();
    #[cfg(feature = "runtime-debug")]
    let waker = Waker::from(signal.clone());
    #[cfg(not(feature = "runtime-debug"))]
    let waker = Waker::from(signal);
    loop {
        #[cfg(feature = "runtime-debug")]
        let turn = signal.1.poll();
        if let Poll::Ready(value) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            #[cfg(feature = "runtime-debug")]
            turn.ready();
            return value;
        }
        #[cfg(feature = "runtime-debug")]
        turn.pending(|| false);
        #[cfg(feature = "runtime-debug")]
        ritsu::runtime_debug::event(ritsu::runtime_debug::Event::Park);
        std::thread::park();
    }
}

/// Check a condition until it holds. The watchdog ends a wait that never does.
pub fn until(mut condition: impl FnMut() -> bool) {
    while !condition() {
        std::thread::sleep(Duration::from_micros(50));
    }
}
