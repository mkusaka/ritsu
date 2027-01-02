use super::{AtomicBool, Mutex, Ordering};
use futures_task::ArcWake;
use std::{sync::Arc, task::Waker};

#[path = "fanout.rs"]
mod fanout;
pub(crate) use fanout::Side;

struct Callback;

impl fanout::Dispatch<Waker> for Callback {
    fn send(&mut self, w: Waker) {
        w.wake();
    }
}

/// Waking one half is not enough, since it may have stopped polling.
#[derive(Default)]
pub(crate) struct Wakers {
    sides: Mutex<fanout::Pair<Waker>>,
    woken: AtomicBool,
}

impl Wakers {
    pub(super) fn is_woken(&self) -> bool {
        self.woken.load(Ordering::Acquire)
    }

    pub(super) fn register(&self, side: Side, waker: &Waker) {
        let waker = waker.clone();
        let old = fanout::register(&mut self.sides.lock().unwrap(), side, waker);
        drop(old);
        self.woken.store(false, Ordering::Release);
    }

    /// This side is running but the other one may wait for completion too.
    pub(super) fn finish(&self, side: Side) {
        let sides = fanout::detach(&mut self.sides.lock().unwrap());
        fanout::deliver(sides, Some(side), &mut Callback);
    }

    pub(crate) fn wake_all(&self) {
        let sides = fanout::detach(&mut self.sides.lock().unwrap());
        fanout::deliver(sides, None, &mut Callback);
    }
}

impl ArcWake for Wakers {
    fn wake_by_ref(wakers: &Arc<Self>) {
        wakers.woken.store(true, Ordering::Release);
        wakers.wake_all();
    }
}
