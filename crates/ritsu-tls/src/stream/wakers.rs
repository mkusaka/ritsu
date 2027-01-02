use super::{AtomicBool, Mutex, Ordering};
use std::{
    sync::Arc,
    task::{Wake, Waker},
};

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
        #[expect(
            clippy::unwrap_used,
            reason = "register holds a private mutex only for fanout bookkeeping and cannot call a peer"
        )]
        let old = fanout::register(&mut self.sides.lock().unwrap(), side, waker);
        drop(old);
        self.woken.store(false, Ordering::Release);
    }

    /// This side is running but the other one may wait for completion too.
    #[expect(
        clippy::unwrap_used,
        reason = "finish detaches under the private mutex before any foreign waker runs"
    )]
    pub(super) fn finish(&self, side: Side) {
        let sides = fanout::detach(&mut self.sides.lock().unwrap());
        fanout::deliver(sides, Some(side), &mut Callback);
    }

    #[expect(
        clippy::unwrap_used,
        reason = "wake_all detaches under the private mutex before any foreign waker runs"
    )]
    pub(crate) fn wake_all(&self) {
        let sides = fanout::detach(&mut self.sides.lock().unwrap());
        fanout::deliver(sides, None, &mut Callback);
    }
}

impl Wake for Wakers {
    fn wake(self: Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        self.wake_all();
    }
}
