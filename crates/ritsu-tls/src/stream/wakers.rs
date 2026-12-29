use super::{AtomicBool, Mutex, Ordering};
use std::{
    sync::Arc,
    task::{Wake, Waker},
};

/// Which half polls. Both may wait for the same send.
#[derive(Clone, Copy)]
pub(crate) enum Side {
    Read,
    Write,
}

/// Waking one half is not enough, since it may have stopped polling.
#[derive(Default)]
pub(crate) struct Wakers {
    sides: Mutex<[Option<Waker>; 2]>,
    woken: AtomicBool,
}

impl Wakers {
    pub(super) fn is_woken(&self) -> bool {
        self.woken.load(Ordering::Acquire)
    }

    pub(super) fn register(&self, side: Side, waker: &Waker) {
        let waker = waker.clone();
        let old = self.sides.lock().unwrap()[side as usize].replace(waker);
        drop(old);
        self.woken.store(false, Ordering::Release);
    }

    /// This side is running but the other one may wait for completion too.
    pub(super) fn finish(&self, side: Side) {
        let own = self.sides.lock().unwrap()[side as usize].take();
        drop(own);
        self.wake_all();
    }

    pub(crate) fn wake_all(&self) {
        let wakers = std::mem::take(&mut *self.sides.lock().unwrap());
        wakers.into_iter().flatten().for_each(Waker::wake);
    }
}

impl Wake for Wakers {
    fn wake(self: Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        self.wake_all();
    }
}
