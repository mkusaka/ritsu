//! Poll futures by hand with wakers that record what happened to them.

use crate::adapter::local_executor;
use ritsu::coop::checkpoint;
use std::{
    future::{poll_fn, Future},
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

#[derive(Default)]
struct Beat(AtomicUsize);
impl Wake for Beat {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A future together with every waker it was polled with.
pub struct Probe<'a, T> {
    future: Option<Pin<Box<dyn Future<Output = T> + 'a>>>,
    latest: Option<Arc<Beat>>,
    replaced: Vec<Arc<Beat>>,
    starved: bool,
}

impl<'a, T> Probe<'a, T> {
    pub fn new(future: impl Future<Output = T> + 'a) -> Self {
        Self {
            future: Some(Box::pin(future)),
            latest: None,
            replaced: Vec::new(),
            starved: false,
        }
    }
    pub fn polled(&self) -> bool {
        self.latest.is_some()
    }
    /// Whether an executor would poll this future now. True before the first
    /// poll and after a wake of the waker used in the latest poll.
    pub fn woken(&self) -> bool {
        self.latest
            .as_ref()
            .is_none_or(|beat| beat.0.load(Ordering::SeqCst) > 0)
    }
    /// Poll once. A fresh waker replaces the previous one. Otherwise the same
    /// waker is used again and its count restarts.
    pub fn poll(&mut self, fresh: bool) -> Poll<T> {
        if fresh || self.latest.is_none() {
            if let Some(beat) = self.latest.take() {
                // It was the current waker until now, so forget its wakes.
                beat.0.store(0, Ordering::SeqCst);
                self.replaced.push(beat);
            }
            self.latest = Some(Arc::default());
        }
        let beat = self.latest.clone().unwrap();
        beat.0.store(0, Ordering::SeqCst);
        self.starved = false;
        let waker = Waker::from(beat);
        let future = self.future.as_mut().expect("polled after completion");
        let result = future.as_mut().poll(&mut Context::from_waker(&waker));
        if result.is_ready() {
            self.future = None;
        }
        result
    }
    /// Poll inside a ritsu executor whose cooperative budget is used up. An
    /// operation may then wake itself and return pending without progress.
    pub fn poll_starved(&mut self, fresh: bool) -> Poll<T> {
        let mut result = Poll::Pending;
        local_executor().run_until(poll_fn(|cx| {
            let mut spent = false;
            for _ in 0..10_000 {
                spent = pin!(checkpoint()).poll(cx).is_pending();
                if spent {
                    break;
                }
            }
            assert!(spent, "the budget has no end");
            result = self.poll(fresh);
            Poll::Ready(())
        }));
        self.starved = result.is_pending() && self.woken();
        result
    }
    /// Whether the latest poll only yielded for lack of budget.
    pub fn starved(&self) -> bool {
        self.starved
    }
    /// Wakes delivered to a waker after another one replaced it.
    pub fn stale_wakes(&self) -> usize {
        let counts = self.replaced.iter().map(|b| b.0.load(Ordering::SeqCst));
        counts.sum()
    }
    /// Like [`retire`](Self::retire), but wait until no clone is left. Another
    /// thread may have taken a waker and be about to call it. The watchdog
    /// ends a wait for a clone that stays.
    pub fn retire_settled(mut self) {
        self.future = None;
        let wakers = || self.replaced.iter().chain(&self.latest);
        crate::chaos::until(|| wakers().all(|beat| Arc::strong_count(beat) == 1));
    }
    /// Drop the future and return how many clones of its wakers survive. They
    /// belong to registrations that were not withdrawn.
    pub fn retire(mut self) -> usize {
        self.future = None;
        let wakers = self.replaced.iter().chain(&self.latest);
        wakers.map(|beat| Arc::strong_count(beat) - 1).sum()
    }
}
